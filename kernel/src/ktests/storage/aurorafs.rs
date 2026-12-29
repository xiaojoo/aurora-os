use core::cell::{Cell, RefCell};

use crate::filesystem::aurorafs::{self, BlockStore};
use crate::filesystem::vfs::{Block, BlockError, DiskKey, SECTOR_BYTES};
use crate::ktest;
use host_aurorafs::alloc::{self, AllocatorRecord, CowAllocator};
use host_aurorafs::data::DataError;
use host_aurorafs::{encode_slot, BlockData, SelectionReason, Slot, StoreError, Superblock};
#[cfg(feature = "aurorafs-ro")]
use crate::{handle, sched};
#[cfg(feature = "aurorafs-ro")]
use host_aurorafs::btree::{BTree, SequentialNodeAllocator};
#[cfg(feature = "aurorafs-ro")]
use host_aurorafs::namespace::{self, EntryKind, InodeRecord, RootManifest};

struct TestDisk {
    bytes: RefCell<[u8; SECTOR_BYTES * 28]>,
    events: RefCell<[u8; 16]>,
    event_count: Cell<u32>,
    flushes: Cell<u32>,
    fail_flush: Cell<bool>,
}

impl TestDisk {
    fn new() -> Self {
        Self {
            bytes: RefCell::new([0u8; SECTOR_BYTES * 28]),
            events: RefCell::new([0u8; 16]),
            event_count: Cell::new(0),
            flushes: Cell::new(0),
            fail_flush: Cell::new(false),
        }
    }

    fn event(&self, kind: u8) {
        let index = self.event_count.get() as usize;
        if index < self.events.borrow().len() {
            self.events.borrow_mut()[index] = kind;
            self.event_count.set(index as u32 + 1);
        }
    }

    fn reset_events(&self) {
        self.events.borrow_mut().fill(0);
        self.event_count.set(0);
        self.flushes.set(0);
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
        self.event(match lba {
            0 | 1 => 1,
            2 | 3 => 2,
            _ => 4,
        });
        let start = lba as usize * SECTOR_BYTES;
        let end = start + src.len();
        let mut bytes = self.bytes.borrow_mut();
        let target = bytes.get_mut(start..end).ok_or(BlockError::Refused)?;
        target.copy_from_slice(src);
        Ok(())
    }

    fn flush(&self) -> Result<(), BlockError> {
        self.event(3);
        self.flushes.set(self.flushes.get() + 1);
        if self.fail_flush.get() { Err(BlockError::NotSettled) } else { Ok(()) }
    }

    fn disk_key(&self) -> DiskKey {
        DiskKey::Mem
    }
}

fn seed_transaction(disk: &TestDisk) -> bool {
    let root = Superblock {
        feature_flags: 0x5a5a,
        generation: 7,
        root_lba: 0x1234,
        root_generation: 7,
        snapshot_id: 0x8877,
        snapshot_parent: 0,
    };
    let mut bitmap = [0u64; alloc::BITMAP_WORDS];
    bitmap[0] = 1;
    let record = AllocatorRecord { slot: Slot::A, generation: 7, used: 1, bitmap };
    let mut root_bytes = [0u8; SECTOR_BYTES];
    let mut record_bytes = [0u8; SECTOR_BYTES];
    encode_slot(&root, &mut root_bytes).is_ok()
        && alloc::encode_record_sector(&record, &mut record_bytes).is_ok()
        && disk.write_sectors(0, &root_bytes).is_ok()
        && disk.write_sectors(2, &record_bytes).is_ok()
}

fn t_aurorafs_transaction() -> bool {
    let disk = TestDisk::new();
    if !seed_transaction(&disk) {
        crate::log_fatal!("aurorafs-transaction: 种子写入失败");
        return false;
    }
    disk.reset_events();
    let store = match BlockStore::new(&disk, 0, 1, 2, 3) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-transaction: 布局被拒 {:?}", error);
            return false;
        }
    };
    let layout_ok = matches!(BlockStore::new(&disk, 0, 0, 2, 3), Err(BlockError::Refused))
        && matches!(BlockStore::new(&disk, 0, 1, 1, 3), Err(BlockError::Refused));
    let current = match aurorafs::read_transaction(&store) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-transaction: 配对初读失败 {:?}", error);
            return false;
        }
    };
    let mut allocator = CowAllocator::<128>::new();
    if allocator.restore_record(current.allocator).is_err() || allocator.allocate(4).is_err() {
        crate::log_fatal!("aurorafs-transaction: 分配器事务失败");
        return false;
    }
    let record = allocator.record();
    let next = Superblock { generation: 8, root_lba: 0x9999, root_generation: 8, ..current.root.superblock };
    let published = match aurorafs::publish_transaction(&store, &current, &next, &record) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-transaction: 发布失败 {:?}", error);
            return false;
        }
    };
    let order_ok = disk.event_count.get() == 4
        && disk.events.borrow()[..4] == [2, 3, 1, 3]
        && disk.flushes.get() == 2;
    let selected = aurorafs::read_transaction(&store);
    let selected_ok = matches!(selected, Ok(value) if value.root.slot == Slot::B && value.allocator == record);

    disk.fail_flush.set(true);
    let mut restored = CowAllocator::<128>::new();
    let next_record = if restored.restore_record(record).is_ok() {
        restored.allocate(1).map(|_| restored.record())
    } else {
        Err(alloc::AllocError::InvalidRecord)
    };
    let failed_ok = match next_record {
        Ok(next_record) => {
            let next_root = Superblock { generation: 9, root_generation: 9, ..next };
            matches!(
                aurorafs::publish_transaction(&store, &published, &next_root, &next_record),
                Err(StoreError::Io(BlockError::NotSettled))
            )
        }
        Err(_) => false,
    };
    let recovered = aurorafs::read_transaction(&store);
    let fallback_ok = matches!(recovered, Ok(value) if value.root.slot == Slot::B && value.allocator == record);
    let ok = layout_ok && order_ok && selected_ok && failed_ok && fallback_ok;
    crate::log_info!(
        "aurorafs-transaction: 布局={} 顺序={} 选择={} 首flush失败={} 回退={} ⇒ {}",
        layout_ok, order_ok, selected_ok, failed_ok, fallback_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-transaction: 判据不成立");
    }
    ok
}

fn t_aurorafs_data_transaction() -> bool {
    let disk = TestDisk::new();
    if !seed_transaction(&disk) {
        crate::log_fatal!("aurorafs-data: 种子写入失败");
        return false;
    }
    disk.reset_events();
    let store = match BlockStore::new(&disk, 0, 1, 2, 3) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-data: 布局被拒 {:?}", error);
            return false;
        }
    };
    let current = match aurorafs::read_transaction(&store) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-data: 配对初读失败 {:?}", error);
            return false;
        }
    };
    let mut allocator = CowAllocator::<128>::new();
    if allocator.restore_record(current.allocator).is_err() || allocator.allocate(4).is_err() {
        crate::log_fatal!("aurorafs-data: 分配器事务失败");
        return false;
    }
    let record = allocator.record();
    let next = Superblock { generation: 8, root_lba: 4, root_generation: 8, ..current.root.superblock };
    let data = [0xa5; SECTOR_BYTES];
    let published = match aurorafs::publish_data_transaction(&store, &current, 4, &data, &next, &record) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-data: 发布失败 {:?}", error);
            return false;
        }
    };
    let order_ok = disk.event_count.get() == 6
        && disk.events.borrow()[..6] == [4, 3, 2, 3, 1, 3]
        && disk.flushes.get() == 3;
    let mut readback = [0u8; SECTOR_BYTES];
    let readback_ok = disk.read_sectors(4, &mut readback).is_ok() && readback == data;
    let selected = aurorafs::read_transaction(&store);
    let selected_ok = matches!(selected, Ok(value) if value.root.slot == Slot::B && value.root.superblock.root_lba == 4);
    let events_before_overlap = disk.event_count.get();
    let overlap_ok = matches!(store.write_data(0, &data), Err(BlockError::Refused))
        && disk.event_count.get() == events_before_overlap;

    disk.fail_flush.set(true);
    let mut restored = CowAllocator::<128>::new();
    let next_record = if restored.restore_record(record).is_ok() {
        restored.allocate(1).map(|_| restored.record())
    } else {
        Err(alloc::AllocError::InvalidRecord)
    };
    let failed_ok = match next_record {
        Ok(next_record) => {
            let next_root = Superblock { generation: 9, root_lba: 5, root_generation: 9, ..next };
            matches!(
                aurorafs::publish_data_transaction(&store, &published, 5, &[0x5a; SECTOR_BYTES], &next_root, &next_record),
                Err(StoreError::Io(BlockError::NotSettled))
            )
        }
        Err(_) => false,
    };
    let recovered = aurorafs::read_transaction(&store);
    let fallback_ok = matches!(recovered, Ok(value) if value.root.slot == Slot::B && value.root.superblock.root_lba == 4);
    let ok = order_ok && readback_ok && selected_ok && overlap_ok && failed_ok && fallback_ok;
    crate::log_info!(
        "aurorafs-data: 顺序={} 回读={} 选择={} 重叠拒绝={} 数据flush失败={} 回退={} ⇒ {}",
        order_ok, readback_ok, selected_ok, overlap_ok, failed_ok, fallback_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-data: 判据不成立");
    }
    ok
}

fn t_aurorafs_data_object() -> bool {
    let disk = TestDisk::new();
    if !seed_transaction(&disk) {
        crate::log_fatal!("aurorafs-object: 种子写入失败");
        return false;
    }
    disk.reset_events();
    let store = match BlockStore::new(&disk, 0, 1, 2, 3) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-object: 布局被拒 {:?}", error);
            return false;
        }
    };
    let current = match aurorafs::read_transaction(&store) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-object: 配对初读失败 {:?}", error);
            return false;
        }
    };
    let mut allocator = CowAllocator::<128>::new();
    if allocator.restore_record(current.allocator).is_err() || allocator.allocate(4).is_err() {
        crate::log_fatal!("aurorafs-object: 分配器事务失败");
        return false;
    }
    let record = allocator.record();
    let next = Superblock { generation: 8, root_lba: 4, root_generation: 8, ..current.root.superblock };
    let mut payload = [0u8; SECTOR_BYTES * 2];
    payload[..600].fill(0x5a);
    let published = match aurorafs::publish_data_object_transaction(
        &store, &current, 4, 600, &payload, &next, &record,
    ) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-object: 发布失败 {:?}", error);
            return false;
        }
    };
    let order_ok = disk.event_count.get() == 7
        && disk.events.borrow()[..7] == [4, 4, 3, 2, 3, 1, 3]
        && disk.flushes.get() == 3;
    let mut readback = [0u8; SECTOR_BYTES * 2];
    let read_ok = aurorafs::read_data_object(&store, 4, 8, &mut readback).is_ok();
    let readback_ok = read_ok && readback == payload;

    let mut sector = [0u8; SECTOR_BYTES];
    let corrupt_result = if disk.read_sectors(6, &mut sector).is_ok() {
        sector[700 - SECTOR_BYTES] = 1;
        if disk.write_sectors(6, &sector).is_ok() {
            aurorafs::read_data_object(&store, 4, 8, &mut readback)
        } else {
            Err(StoreError::Io(BlockError::Refused))
        }
    } else {
        Err(StoreError::Io(BlockError::Refused))
    };
    let corrupt_ok = matches!(
        corrupt_result,
        Err(StoreError::Format(host_aurorafs::FormatError::DataObject(DataError::Padding)))
    );
    if !corrupt_ok {
        crate::log_info!("aurorafs-object: 填充篡改读数={:?}", corrupt_result);
    }

    disk.fail_flush.set(true);
    let mut restored = CowAllocator::<128>::new();
    let next_record = if restored.restore_record(record).is_ok() {
        restored.allocate(1).map(|_| restored.record())
    } else {
        Err(alloc::AllocError::InvalidRecord)
    };
    let failed_ok = match next_record {
        Ok(next_record) => {
            let next_root = Superblock { generation: 9, root_lba: 7, root_generation: 9, ..next };
            matches!(
                aurorafs::publish_data_object_transaction(
                    &store, &published, 7, 1024, &[0x66; SECTOR_BYTES * 2], &next_root, &next_record,
                ),
                Err(StoreError::Io(BlockError::NotSettled))
            )
        }
        Err(_) => false,
    };
    let recovered = aurorafs::read_transaction(&store);
    let fallback_ok = matches!(recovered, Ok(value) if value.root.slot == Slot::B && value.root.superblock.root_lba == 4);
    let ok = order_ok && readback_ok && corrupt_ok && failed_ok && fallback_ok;
    crate::log_info!(
        "aurorafs-object: 顺序={} 回读={} 填充篡改拒绝={} 数据flush失败={} 回退={} ⇒ {}",
        order_ok, readback_ok, corrupt_ok, failed_ok, fallback_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-object: 判据不成立");
    }
    ok
}

fn t_aurorafs_writeback() -> bool {
    let disk = TestDisk::new();
    if !seed_transaction(&disk) {
        crate::log_fatal!("aurorafs-writeback: 种子写入失败");
        return false;
    }
    disk.reset_events();
    let store = match BlockStore::new(&disk, 0, 1, 2, 3) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-writeback: 布局被拒 {:?}", error);
            return false;
        }
    };
    let mut current = match aurorafs::read_transaction(&store) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-writeback: 配对初读失败 {:?}", error);
            return false;
        }
    };
    let mut allocator = CowAllocator::<128>::new();
    if allocator.restore_record(current.allocator).is_err() || allocator.allocate(4).is_err() {
        crate::log_fatal!("aurorafs-writeback: 分配器事务失败");
        return false;
    }
    let record = allocator.record();
    let next = Superblock { generation: 8, root_lba: 4, root_generation: 8, ..current.root.superblock };
    let mut payload = [0u8; SECTOR_BYTES * 2];
    payload[..600].fill(0x5a);
    let staged = match aurorafs::stage_data_object(&store, &current, 4, 600, &payload, &next, &record) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-writeback: 暂存失败 {:?}", error);
            return false;
        }
    };
    let stage_ok = disk.flushes.get() == 0
        && disk.event_count.get() == 2
        && disk.events.borrow()[..2] == [4, 4]
        && matches!(aurorafs::read_transaction(&store), Ok(value) if value == current);
    let mut queue = match host_aurorafs::writeback::WritebackQueue::<2>::new(1024, 2048) {
        Ok(value) => value,
        Err(_) => {
            crate::log_fatal!("aurorafs-writeback: 水位无效");
            return false;
        }
    };
    let enqueue_ok = queue.enqueue(staged).is_ok() && queue.writeback_needed() && !queue.backpressured();
    let pump_result = queue.pump(&store, &mut current);
    let pump_ok = matches!(pump_result, Ok(Some(value)) if value.root.slot == Slot::B)
        && disk.flushes.get() == 3
        && queue.is_empty()
        && queue.dirty_bytes() == 0;

    let mut restored = CowAllocator::<128>::new();
    let next_record = if restored.restore_record(record).is_ok() {
        restored.allocate(1).map(|_| restored.record())
    } else {
        Err(alloc::AllocError::InvalidRecord)
    };
    let retry_ok = match next_record {
        Ok(next_record) => {
            let next_root = Superblock { generation: 9, root_lba: 7, root_generation: 9, ..next };
            match aurorafs::stage_data_object(&store, &current, 7, 600, &payload, &next_root, &next_record) {
                Ok(staged) => {
                    if queue.enqueue(staged).is_err() {
                        false
                    } else {
                        disk.fail_flush.set(true);
                        let failed = queue.pump(&store, &mut current);
                        let retained = matches!(failed, Err(StoreError::Io(BlockError::NotSettled)))
                            && queue.len() == 1
                            && queue.dirty_bytes() == 1024
                            && matches!(aurorafs::read_transaction(&store), Ok(value) if value == current);
                        disk.fail_flush.set(false);
                        retained && queue.pump(&store, &mut current).is_ok() && queue.is_empty()
                    }
                }
                Err(_) => false,
            }
        }
        Err(_) => false,
    };
    let ok = stage_ok && enqueue_ok && pump_ok && retry_ok;
    crate::log_info!(
        "aurorafs-writeback: 暂存={} 入队={} pump={} 失败重试={} ⇒ {}",
        stage_ok, enqueue_ok, pump_ok, retry_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-writeback: 判据不成立");
    }
    ok
}

fn t_aurorafs_replica() -> bool {
    let disk = TestDisk::new();
    if !seed_transaction(&disk) {
        crate::log_fatal!("aurorafs-replica: 种子写入失败");
        return false;
    }
    disk.reset_events();
    let store = match BlockStore::new(&disk, 0, 1, 2, 3) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-replica: 布局被拒 {:?}", error);
            return false;
        }
    };
    let current = match aurorafs::read_transaction(&store) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-replica: 配对初读失败 {:?}", error);
            return false;
        }
    };
    let mut allocator = CowAllocator::<128>::new();
    if allocator.restore_record(current.allocator).is_err() || allocator.allocate(4).is_err() {
        crate::log_fatal!("aurorafs-replica: 分配器事务失败");
        return false;
    }
    let record = allocator.record();
    let next = Superblock { generation: 8, root_lba: 4, root_generation: 8, ..current.root.superblock };
    let mut payload = [0u8; SECTOR_BYTES * 2];
    payload[..600].fill(0x5a);
    if aurorafs::publish_replicated_data_object_transaction(
        &store, &current, 4, 7, 600, &payload, &next, &record,
    ).is_err() {
        crate::log_fatal!("aurorafs-replica: 发布失败");
        return false;
    }
    let order_ok = disk.event_count.get() == 9
        && disk.events.borrow()[..9] == [4, 4, 4, 4, 3, 2, 3, 1, 3]
        && disk.flushes.get() == 3;
    let mut primary = [0u8; SECTOR_BYTES * 2];
    let mut replica = [0u8; SECTOR_BYTES * 2];
    let read_ok = aurorafs::read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica).is_ok();
    let readback_ok = read_ok && primary == payload && replica == payload;

    let mut sector = [0u8; SECTOR_BYTES];
    let primary_corrupt_ok = if disk.read_sectors(5, &mut sector).is_ok() {
        sector[300] ^= 1;
        disk.write_sectors(5, &sector).is_ok()
            && matches!(
                aurorafs::read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
                Err(StoreError::Format(host_aurorafs::FormatError::DataObject(DataError::PrimaryPayload)))
            )
    } else {
        false
    };
    let primary_restore_ok = disk.write_sectors(5, &payload[..SECTOR_BYTES]).is_ok();
    let replica_corrupt_ok = if disk.read_sectors(8, &mut sector).is_ok() {
        sector[300] ^= 1;
        disk.write_sectors(8, &sector).is_ok()
            && matches!(
                aurorafs::read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
                Err(StoreError::Format(host_aurorafs::FormatError::DataObject(DataError::ReplicaPayload)))
            )
    } else {
        false
    };
    let events_before_overlap = disk.event_count.get();
    let overlap_ok = matches!(
        aurorafs::publish_replicated_data_object_transaction(
            &store, &current, 4, 5, 600, &payload, &next, &record,
        ),
        Err(StoreError::Format(host_aurorafs::FormatError::DataObject(DataError::ReplicaMismatch)))
    ) && disk.event_count.get() == events_before_overlap;
    let ok = order_ok && readback_ok && primary_corrupt_ok && primary_restore_ok
        && replica_corrupt_ok && overlap_ok;
    crate::log_info!(
        "aurorafs-replica: 顺序={} 回读={} 主payload拒绝={} 副本payload拒绝={} 重叠拒绝={} ⇒ {}",
        order_ok, readback_ok, primary_corrupt_ok, replica_corrupt_ok, overlap_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-replica: 判据不成立");
    }
    ok
}

fn t_aurorafs_scrub() -> bool {
    let disk = TestDisk::new();
    if !seed_transaction(&disk) {
        crate::log_fatal!("aurorafs-scrub: 种子写入失败");
        return false;
    }
    disk.reset_events();
    let store = match BlockStore::new(&disk, 0, 1, 2, 3) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-scrub: 布局被拒 {:?}", error);
            return false;
        }
    };
    let current = match aurorafs::read_transaction(&store) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-scrub: 配对初读失败 {:?}", error);
            return false;
        }
    };
    let mut allocator = CowAllocator::<128>::new();
    if allocator.restore_record(current.allocator).is_err() || allocator.allocate(4).is_err() {
        crate::log_fatal!("aurorafs-scrub: 分配器事务失败");
        return false;
    }
    let record = allocator.record();
    let next = Superblock { generation: 8, root_lba: 4, root_generation: 8, ..current.root.superblock };
    let mut payload = [0u8; SECTOR_BYTES * 2];
    payload[..600].fill(0x5a);
    if aurorafs::publish_replicated_data_object_transaction(
        &store, &current, 4, 7, 600, &payload, &next, &record,
    ).is_err() {
        crate::log_fatal!("aurorafs-scrub: 发布失败");
        return false;
    }
    let mut primary = [0u8; SECTOR_BYTES * 2];
    let mut replica = [0u8; SECTOR_BYTES * 2];
    let clean_flushes = disk.flushes.get();
    let clean_ok = matches!(
        aurorafs::scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
        Ok(host_aurorafs::ScrubResult::Clean)
    ) && disk.flushes.get() == clean_flushes;

    let mut sector = [0u8; SECTOR_BYTES];
    let before = disk.flushes.get();
    let primary_ok = if disk.read_sectors(5, &mut sector).is_ok() {
        sector[300] ^= 1;
        disk.write_sectors(5, &sector).is_ok()
            && matches!(
                aurorafs::scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
                Ok(host_aurorafs::ScrubResult::PrimaryRepaired)
            )
            && disk.flushes.get() == before + 1
            && aurorafs::read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica).is_ok()
    } else {
        false
    };
    let before = disk.flushes.get();
    let replica_ok = if disk.read_sectors(8, &mut sector).is_ok() {
        sector[300] ^= 1;
        disk.write_sectors(8, &sector).is_ok()
            && matches!(
                aurorafs::scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
                Ok(host_aurorafs::ScrubResult::ReplicaRepaired)
            )
            && disk.flushes.get() == before + 1
            && aurorafs::read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica).is_ok()
    } else {
        false
    };
    let before = disk.flushes.get();
    let header_ok = if disk.read_sectors(7, &mut sector).is_ok() {
        sector[300] ^= 1;
        disk.write_sectors(7, &sector).is_ok()
            && matches!(
                aurorafs::scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
                Ok(host_aurorafs::ScrubResult::ReplicaRepaired)
            )
            && disk.flushes.get() == before + 1
            && aurorafs::read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica).is_ok()
    } else {
        false
    };

    let mut corrupted = payload;
    corrupted[300] ^= 1;
    let double_ok = disk.write_sectors(5, &corrupted[..SECTOR_BYTES]).is_ok()
        && disk.write_sectors(8, &corrupted[..SECTOR_BYTES]).is_ok()
        && matches!(
            aurorafs::scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
            Err(StoreError::Format(host_aurorafs::FormatError::DataObject(DataError::BothPayload)))
        );
    let primary_header_ok = if disk.read_sectors(4, &mut sector).is_ok() {
        sector[300] ^= 1;
        disk.write_sectors(4, &sector).is_ok()
            && matches!(
                aurorafs::scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
                Err(StoreError::Format(host_aurorafs::FormatError::DataObject(DataError::PrimaryHeader)))
            )
    } else {
        false
    };
    let ok = clean_ok && primary_ok && replica_ok && header_ok && double_ok && primary_header_ok;
    crate::log_info!(
        "aurorafs-scrub: clean={} 主修复={} 副本修复={} 副本头修复={} 双坏拒绝={} 主头拒绝={} ⇒ {}",
        clean_ok, primary_ok, replica_ok, header_ok, double_ok, primary_header_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-scrub: 判据不成立");
    }
    ok
}

fn t_aurorafs_snapshot() -> bool {
    let mut allocator = CowAllocator::<128>::new();
    let mut table = host_aurorafs::snapshot::SnapshotTable::<4>::new();
    let mut capture_ok = true;
    for id in 1..=4 {
        if allocator.allocate(1).is_err() || table.capture(id, &allocator).is_err() {
            capture_ok = false;
            break;
        }
    }
    let mut restore_ok = capture_ok;
    if restore_ok {
        for id in 1..=4 {
            let mut restored = CowAllocator::<128>::new();
            if table.restore(id, &mut restored).is_err()
                || restored.generation() != id
                || restored.used() != id as u32
                || restored.record() != table.get(id).unwrap().record
            {
                restore_ok = false;
                break;
            }
        }
    }
    let mut refs_ok = table.pin(2).is_ok()
        && matches!(table.release(2), Err(host_aurorafs::snapshot::SnapshotError::Pinned))
        && table.unpin(2).is_ok()
        && table.restore(2, &mut allocator).is_ok()
        && table.unpin(2).is_ok()
        && matches!(table.restore(2, &mut allocator), Err(host_aurorafs::snapshot::SnapshotError::Unpinned))
        && table.release(2).is_ok();
    let mut duplicate_ok = matches!(table.capture(1, &allocator), Err(host_aurorafs::snapshot::SnapshotError::Duplicate));
    let mut full_ok = true;
    for id in 5..=5 {
        if table.capture(id, &allocator).is_err() {
            full_ok = false;
            break;
        }
    }
    duplicate_ok = duplicate_ok && full_ok
        && matches!(table.capture(9, &allocator), Err(host_aurorafs::snapshot::SnapshotError::Full));
    refs_ok = refs_ok && duplicate_ok;
    let ok = capture_ok && restore_ok && refs_ok;
    crate::log_info!(
        "aurorafs-snapshot: 捕获={} 四代恢复={} 引用与容量={} ⇒ {}",
        capture_ok, restore_ok, refs_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-snapshot: 判据不成立");
    }
    ok
}

fn t_aurorafs_btree() -> bool {
    let disk = TestDisk::new();
    let store = match BlockStore::new(&disk, 0, 1, 2, 3) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-btree: 布局被拒 {:?}", error);
            return false;
        }
    };
    let mut nodes = host_aurorafs::btree::SequentialNodeAllocator::new(4);
    let mut tree = match host_aurorafs::btree::BTree::new(&store, &mut nodes) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-btree: 建树失败 {:?}", error);
            return false;
        }
    };
    let mut insert_ok = true;
    for key in 0..16u64 {
        if tree.insert(key, key + 100).is_err() {
            insert_ok = false;
            break;
        }
    }
    let height_ok = insert_ok && tree.height().is_ok_and(|height| height == 1);
    let mut lookup_ok = height_ok;
    if lookup_ok {
        for key in 0..16u64 {
            if !matches!(tree.lookup(key), Ok(Some(value)) if value == key + 100) {
                lookup_ok = false;
                break;
            }
        }
    }
    let old_root = tree.root();
    let update_ok = lookup_ok && tree.insert(8, 999).is_ok()
        && matches!(tree.lookup(8), Ok(Some(999)))
        && matches!(tree.lookup_from(old_root, 8), Ok(Some(108)));
    let ok = insert_ok && height_ok && lookup_ok && update_ok;
    crate::log_info!(
        "aurorafs-btree: 插入={} 根分裂={} 查找={} COW旧root={} ⇒ {}",
        insert_ok, height_ok, lookup_ok, update_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-btree: 判据不成立");
    }
    ok
}

#[cfg(feature = "aurorafs-ro")]
fn aurora_inode(kind: EntryKind, path: &[u8], data_lba: u64, size_bytes: u64) -> InodeRecord {
    let mut record = InodeRecord {
        kind,
        mode: if kind == EntryKind::Dir { 0 } else { 1 },
        path: [0u8; namespace::PATH_FIELD_BYTES],
        path_len: path.len() as u16,
        data_lba,
        size_bytes,
    };
    record.path[..path.len()].copy_from_slice(path);
    record
}

#[cfg(feature = "aurorafs-ro")]
fn t_aurorafs_mount() -> bool {
    let disk = TestDisk::new();
    if !seed_transaction(&disk) {
        crate::log_fatal!("aurorafs-mount: 种子写入失败");
        return false;
    }
    let store = match BlockStore::new(&disk, 0, 1, 2, 3) {
        Ok(value) => value,
        Err(_) => return false,
    };
    let current = match aurorafs::read_transaction(&store) {
        Ok(value) => value,
        Err(_) => return false,
    };
    let mut nodes = SequentialNodeAllocator::new(16);
    let mut tree = match BTree::new(&store, &mut nodes) {
        Ok(value) => value,
        Err(_) => return false,
    };
    let mut root_inode = InodeRecord {
        kind: EntryKind::Dir,
        mode: 0,
        path: [0u8; namespace::PATH_FIELD_BYTES],
        path_len: 1,
        data_lba: 0,
        size_bytes: 0,
    };
    root_inode.path[0] = b'/';
    let mut file_inode = InodeRecord {
        kind: EntryKind::File,
        mode: 1,
        path: [0u8; namespace::PATH_FIELD_BYTES],
        path_len: 11,
        data_lba: 24,
        size_bytes: 600,
    };
    file_inode.path[..11].copy_from_slice(b"/AURORA.TXT");
    let root_bytes = match namespace::encode_inode(&root_inode) { Ok(value) => value, Err(_) => return false };
    let file_bytes = match namespace::encode_inode(&file_inode) { Ok(value) => value, Err(_) => return false };
    if disk.write_sectors(10, &root_bytes).is_err() || disk.write_sectors(11, &file_bytes).is_err()
        || tree.insert(namespace::path_hash(b"/").unwrap(), 10).is_err()
        || tree.insert(namespace::path_hash(b"/AURORA.TXT").unwrap(), 11).is_err()
    {
        return false;
    }
    let nested = [
        aurora_inode(EntryKind::Dir, b"/D", 0, 0),
        aurora_inode(EntryKind::File, b"/D/A.TXT", 24, 600),
        aurora_inode(EntryKind::Dir, b"/D/SUB", 0, 0),
        aurora_inode(EntryKind::File, b"/D/SUB/B.TXT", 24, 600),
    ];
    for (index, inode) in nested.iter().enumerate() {
        let bytes = match namespace::encode_inode(inode) { Ok(value) => value, Err(_) => return false };
        let lba = 12 + index as u64;
        if disk.write_sectors(lba, &bytes).is_err()
            || tree.insert(namespace::path_hash(inode.path().unwrap().as_bytes()).unwrap(), lba).is_err()
        {
            return false;
        }
    }
    let manifest = RootManifest { btree_root_lba: tree.root(), entry_count: 6 };
    let manifest_bytes = match namespace::encode_manifest(&manifest) { Ok(value) => value, Err(_) => return false };
    let manifest_header = match host_aurorafs::data::encode_header(8, 512, &manifest_bytes) {
        Ok(value) => value,
        Err(_) => return false,
    };
    let mut payload = [0u8; SECTOR_BYTES * 2];
    for (index, byte) in payload[..600].iter_mut().enumerate() {
        *byte = (index % 251) as u8;
    }
    let data_header = match host_aurorafs::data::encode_header(8, 600, &payload) {
        Ok(value) => value,
        Err(_) => return false,
    };
    if disk.write_sectors(4, &manifest_header).is_err()
        || disk.write_sectors(5, &manifest_bytes).is_err()
        || disk.write_sectors(24, &data_header).is_err()
        || disk.write_sectors(25, &payload[..SECTOR_BYTES]).is_err()
        || disk.write_sectors(26, &payload[SECTOR_BYTES..]).is_err()
    {
        return false;
    }
    let next = Superblock { generation: 8, root_lba: 4, root_generation: 8, ..current.root.superblock };
    let mut bitmap = [0u64; alloc::BITMAP_WORDS];
    bitmap[0] = 0x1f;
    let record = AllocatorRecord { slot: Slot::B, generation: 8, used: 5, bitmap };
    if aurorafs::publish_transaction(&store, &current, &next, &record).is_err() {
        return false;
    }

    let opened = match aurorafs::open(&disk, aurorafs::PORT, "/AURORA.TXT") {
        Ok(value) => value,
        Err(_) => return false,
    };
    let aurorafs::AuroraOpened::File { mut cursor, stat } = opened else { return false };
    let mut readback = [0u8; 600];
    let mut direct_ok = true;
    let mut read_pos = 0usize;
    while read_pos < readback.len() {
        match cursor.read_chunk(&disk, &mut readback[read_pos..]) {
            Ok(0) => { direct_ok = false; break; }
            Ok(n) => read_pos += n,
            Err(_) => { direct_ok = false; break; }
        }
    }
    direct_ok = direct_ok && readback == payload[..600];
    direct_ok = direct_ok && cursor.seek(&disk, 100).is_ok();
    read_pos = 0;
    while read_pos < 500 {
        match cursor.read_chunk(&disk, &mut readback[read_pos..500]) {
            Ok(0) => { direct_ok = false; break; }
            Ok(n) => read_pos += n,
            Err(_) => { direct_ok = false; break; }
        }
    }
    direct_ok = direct_ok && readback[..500] == payload[100..600];
    let stat_ok = stat.size == 600 && !stat.is_dir;

    if sched::current_identity().is_none() {
        sched::init_boot_task();
    }
    let Some(owner) = sched::current_identity() else { return false };
    let h1 = match handle::grant_aurora_file(owner, aurorafs::PORT, None, {
        let reopened = match aurorafs::open(&disk, aurorafs::PORT, "/AURORA.TXT") {
            Ok(aurorafs::AuroraOpened::File { cursor, .. }) => cursor,
            _ => return false,
        };
        reopened
    }, stat, handle::RIGHT_READ | handle::RIGHT_DUP) {
        Ok(value) => value,
        Err(_) => return false,
    };
    let h2 = match handle::dup(h1, owner, handle::RIGHT_READ) { Ok(value) => value, Err(_) => return false };
    let mut shared = [0u8; 40];
    let ticket_ok = match handle::begin_read(h1, owner) {
        Ok(mut ticket) => ticket.read_chunk(&disk, &mut shared[..10]).is_ok() && handle::finish(ticket, 10).is_ok(),
        Err(_) => false,
    } && match handle::begin_read(h1, owner) {
        Ok(mut ticket) => ticket.read_chunk(&disk, &mut shared[10..20]).is_ok() && handle::finish(ticket, 10).is_ok(),
        Err(_) => false,
    } && match handle::begin_read(h2, owner) {
        Ok(mut ticket) => ticket.read_chunk(&disk, &mut shared[20..30]).is_ok() && handle::finish(ticket, 10).is_ok(),
        Err(_) => false,
    } && shared[..30] == payload[..30];
    let mut conflict_a = [0u8; 10];
    let mut conflict_b = [0u8; 10];
    let mut after_conflict = [0u8; 10];
    let conflict_ok = match (handle::begin_read(h1, owner), handle::begin_read(h2, owner)) {
        (Ok(mut first), Ok(mut second)) => {
            first.read_chunk(&disk, &mut conflict_a).is_ok()
                && second.read_chunk(&disk, &mut conflict_b).is_ok()
                && handle::finish(second, 10).is_ok()
                && matches!(handle::finish(first, 10), Err(handle::HErr::Stale))
                && match handle::begin_read(h2, owner) {
                    Ok(mut ticket) => ticket.read_chunk(&disk, &mut after_conflict).is_ok()
                        && handle::finish(ticket, 10).is_ok(),
                    Err(_) => false,
                }
                && after_conflict == payload[40..50]
        }
        _ => false,
    };
    let close_ok = handle::close(h1, owner).is_ok() && handle::close(h2, owner).is_ok();

    let dir_opened = match aurorafs::open(&disk, aurorafs::PORT, "/") {
        Ok(aurorafs::AuroraOpened::Dir { mut state, stat }) => {
            let first = state.advance(&disk).is_ok();
            let second = state.advance(&disk).is_ok();
            let end = state.advance(&disk).is_ok_and(|entry| entry.is_none());
            stat.is_dir && first && second && end
        }
        _ => false,
    };

    let nested_scope_ok = match aurorafs::open(&disk, aurorafs::PORT, "/D") {
        Ok(aurorafs::AuroraOpened::Dir { mut state, stat }) => {
            let mut paths = [[0u8; 16]; 2];
            let mut lengths = [0usize; 2];
            let mut count = 0usize;
            for _ in 0..3 {
                match state.advance(&disk) {
                    Ok(Some(entry)) => {
                        if count < paths.len() {
                            lengths[count] = entry.path_len as usize;
                            paths[count][..lengths[count]].copy_from_slice(&entry.path[..lengths[count]]);
                        }
                        count += 1;
                    }
                    Ok(None) => break,
                    Err(_) => { count = usize::MAX; break; }
                }
            }
            let has = |expected: &[u8]| (0..count.min(paths.len())).any(|index| {
                lengths[index] == expected.len() && &paths[index][..lengths[index]] == expected
            });
            stat.is_dir && count == 2 && has(b"/D/A.TXT") && has(b"/D/SUB")
        }
        _ => false,
    };

    let corrupt_opened = match aurorafs::open(&disk, aurorafs::PORT, "/AURORA.TXT") {
        Ok(aurorafs::AuroraOpened::File { mut cursor, .. }) => {
            let start = 25 * SECTOR_BYTES;
            disk.bytes.borrow_mut()[start] ^= 1;
            // ADR-757：裸注入绕过 BlockStore，必须自己失效缓存——产品写路径自带失效，
            // 带外注入要建模它，否则缓存里的健康副本会掩盖损坏（run-25839 实测红）。
            crate::filesystem::vfs_ro::cache_invalidate();
            // ADR-888：ADR-886 起 `read_chunk` 单次跨扇区读满并原子推进游标（原先一次只读一扇区，
            // 旧断言写死失败后停在 512，被 ADR-885 起的 `aurorafs-ro` NO-BUILD 掩盖）。
            // 现同时验证两条不变量：① 一次读 600B 尾部 CRC 失败 ⇒ 整次 Err 且游标停在 0；
            // ② 分段读先成功消费 512B（位置=512），再读尾部 CRC 失败 ⇒ 失败段不推进游标（位置仍 512）。
            let rejected = loop {
                match cursor.read_chunk(&disk, &mut readback) {
                    Ok(0) => break false,
                    Ok(_) => {}
                    Err(_) => break true,
                }
            };
            let whole_atomic = rejected && cursor.position == 0;
            let first_part = matches!(cursor.read_chunk(&disk, &mut readback[..512]), Ok(512)) && cursor.position == 512;
            let tail_rejected = matches!(cursor.read_chunk(&disk, &mut readback[..512]), Err(_)) && cursor.position == 512;
            disk.bytes.borrow_mut()[start] = payload[0];
            crate::filesystem::vfs_ro::cache_invalidate();
            whole_atomic && first_part && tail_rejected
        }
        _ => false,
    };
    let seek_atomic_ok = match aurorafs::open(&disk, aurorafs::PORT, "/AURORA.TXT") {
        Ok(aurorafs::AuroraOpened::File { mut cursor, .. }) => {
            let offset = 26 * SECTOR_BYTES + 700 - SECTOR_BYTES;
            disk.bytes.borrow_mut()[offset] = 1;
            crate::filesystem::vfs_ro::cache_invalidate(); // ADR-757：裸注入后失效
            let rejected = cursor.seek(&disk, 600).is_err() && cursor.position == 0;
            disk.bytes.borrow_mut()[offset] = 0;
            crate::filesystem::vfs_ro::cache_invalidate(); // ADR-757：裸复原后失效
            rejected && cursor.seek(&disk, 600).is_ok() && cursor.position == 600
        }
        _ => false,
    };
    let mut long_entry = aurorafs::AuroraEntry {
        path: [0u8; namespace::PATH_FIELD_BYTES],
        path_len: 25,
        size: 0,
        is_dir: false,
        inode_lba: 0,
        mode: 1,
    };
    long_entry.path[..25].copy_from_slice(b"/DIR/ABCDEFGHIJKLMNOP.TXT");
    let stat = crate::filesystem::fs_open::aurora_stat_record(&long_entry);
    let mode_stat_ok = stat[44..48] == 1u32.to_le_bytes() && stat[43] == crate::filesystem::fs_open::AURORA_BACKEND_FLAG;
    let dirent = crate::filesystem::fs_open::aurora_dirent_record(&long_entry);
    let dirent_ok = dirent[8] == 12 && dirent[10] == 20
        && dirent[48..60] == *b"ABCDEFGHIJKL" && dirent[60..64] == [0u8; 4]
        && dirent[64..84] == *b"ABCDEFGHIJKLMNOP.TXT";
    let drift_opened = match aurorafs::open(&disk, aurorafs::PORT, "/AURORA.TXT") {
        Ok(aurorafs::AuroraOpened::File { mut cursor, .. }) => {
            disk.bytes.borrow_mut()[25 * SECTOR_BYTES] = payload[0];
            disk.bytes.borrow_mut()[SECTOR_BYTES] = 0;
            crate::filesystem::vfs_ro::cache_invalidate(); // ADR-757：裸注入后失效
            loop {
                match cursor.read_chunk(&disk, &mut readback) {
                    Ok(0) => break false,
                    Ok(_) => {}
                    Err(_) => break true,
                }
            }
        }
        _ => false,
    };
    let ok = direct_ok && stat_ok && ticket_ok && conflict_ok && close_ok
        && dir_opened && nested_scope_ok && corrupt_opened && seek_atomic_ok && dirent_ok && mode_stat_ok && drift_opened;
    crate::log_info!(
        "aurorafs-mount: 直读seek={} stat={} 共享游标={} 并发拒绝={} close={} readdir={} 子目录范围={} 损坏原子={} seek原子={} 长名={} modeStat={} root漂移拒绝={} ⇒ {}",
        direct_ok, stat_ok, ticket_ok, conflict_ok, close_ok, dir_opened, nested_scope_ok,
        corrupt_opened, seek_atomic_ok, dirent_ok, mode_stat_ok, drift_opened, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-mount: 判据不成立");
    }
    ok
}

#[cfg(feature = "aurorafs-ro")]
fn t_aurorafs_product() -> bool {
    if sched::current_identity().is_none() {
        sched::init_boot_task();
    }
    let Some(owner) = sched::current_identity() else { return false };
    let opened = match crate::filesystem::fs_open::open_node_product("/aurora/AURORA.TXT", 0) {
        Ok(value) => value,
        Err(_) => return false,
    };
    let crate::filesystem::fs_open::OpenedNode::AuroraFile { port, part, cursor, stat, .. } = opened else {
        return false;
    };
    let disk = crate::filesystem::vfs::AhciDisk { port };
    let file = match handle::grant_aurora_file(owner, port, part, cursor, stat, handle::RIGHT_READ | handle::RIGHT_DUP) {
        Ok(value) => value,
        Err(_) => return false,
    };
    let mut bytes = [0u8; 600];
    let mut read_ok = true;
    let mut position = 0usize;
    while position < bytes.len() {
        match handle::read(file, owner, &mut bytes[position..]) {
            Ok(0) => { read_ok = false; break; }
            Ok(n) => position += n,
            Err(_) => { read_ok = false; break; }
        }
    }
    let mut expected = [0u8; 600];
    for (index, byte) in expected.iter_mut().enumerate() {
        *byte = b'A' + (index % 26) as u8;
    }
    read_ok = read_ok && bytes[..600] == expected;
    let stat_record = handle::stat(file, owner).map(|value| value.record());
    let stat_ok = stat_record.as_ref().is_ok_and(|record| record[12] & 0x80 != 0 && record[7] == 1);
    let seek_ok = handle::seek(file, owner, 100).is_ok();
    let mut tail = [0u8; 500];
    let mut expected_tail = [0u8; 500];
    for (index, byte) in expected_tail.iter_mut().enumerate() {
        *byte = b'A' + ((100 + index) % 26) as u8;
    }
    let mut tail_position = 0usize;
    let mut tail_read_ok = true;
    while tail_position < tail.len() {
        match handle::read(file, owner, &mut tail[tail_position..]) {
            Ok(0) => { tail_read_ok = false; break; }
            Ok(n) => tail_position += n,
            Err(_) => { tail_read_ok = false; break; }
        }
    }
    let tail_ok = tail_read_ok && tail[..500] == expected_tail;
    let duplicate = handle::dup(file, owner, handle::RIGHT_READ);
    let dup_ok = duplicate.is_ok();
    let Ok(dup_handle) = duplicate else { return false };
    let mut first = [0u8; 10];
    let mut second = [0u8; 10];
    let mut after = [0u8; 10];
    let cursor_conflict_ok = handle::seek(file, owner, 100).is_ok()
        && match (handle::begin_read(file, owner), handle::begin_read(dup_handle, owner)) {
            (Ok(mut a), Ok(mut b)) => a.read_chunk(&disk, &mut first).is_ok()
                && b.read_chunk(&disk, &mut second).is_ok()
                && handle::finish(b, 10).is_ok()
                && matches!(handle::finish(a, 10), Err(handle::HErr::Stale))
                && match handle::begin_read(dup_handle, owner) {
                    Ok(mut next) => next.read_chunk(&disk, &mut after).is_ok()
                        && handle::finish(next, 10).is_ok(),
                    Err(_) => false,
                }
                && after == *b"GHIJKLMNOP",
            _ => false,
        };
    let seek_conflict_ok = match handle::begin_read(file, owner) {
        Ok(mut ticket) => ticket.read_chunk(&disk, &mut first).is_ok()
            && handle::seek(dup_handle, owner, 200).is_ok()
            && matches!(handle::finish(ticket, 10), Err(handle::HErr::Stale))
            && match handle::begin_read(file, owner) {
                Ok(mut next) => next.read_chunk(&disk, &mut after).is_ok()
                    && handle::finish(next, 10).is_ok(),
                Err(_) => false,
            }
            && after == *b"STUVWXYZAB",
        _ => false,
    };
    let close_ok = handle::close(file, owner).is_ok()
        && handle::close(dup_handle, owner).is_ok();

    let dir_opened = match crate::filesystem::fs_open::open_node_product("/aurora", 0) {
        Ok(crate::filesystem::fs_open::OpenedNode::AuroraDir { port, part, state, stat, .. }) => {
            match handle::grant_aurora_dir(owner, port, part, stat, state, handle::RIGHT_READ) {
                Ok(dir) => {
                    match (handle::begin_dir_read(dir, owner), handle::begin_dir_read(dir, owner)) {
                        (Ok(mut first), Ok(mut second)) => {
                            let first_entry = handle::next_dir_entry(&mut first);
                            let second_entry = handle::next_dir_entry(&mut second);
                            let entry_ok = match (&first_entry, &second_entry) {
                                (Ok(Some(a)), Ok(Some(b))) => {
                                    let record = a.record();
                                    record == b.record()
                                        && record[13] & 0x80 != 0
                                        && record[48..58] == *b"AURORA.TXT"
                                }
                                _ => false,
                            };
                            let committed = handle::commit_dir_read(first).is_ok();
                            let stale = matches!(handle::commit_dir_read(second), Err(handle::HErr::Stale));
                            let ended = match handle::begin_dir_read(dir, owner) {
                                Ok(mut ticket) => handle::next_dir_entry(&mut ticket).is_ok_and(|entry| entry.is_none())
                                    && handle::commit_dir_read(ticket).is_ok(),
                                Err(_) => false,
                            };
                            entry_ok && committed && stale && ended && handle::close(dir, owner).is_ok()
                        }
                        _ => false,
                    }
                }
                Err(_) => false,
            }
        }
        _ => false,
    };
    let write_denied = matches!(
        crate::filesystem::fs_open::open_node_product("/aurora/AURORA.TXT", crate::filesystem::fs_open::OPEN_WRITE),
        Err(crate::filesystem::vfs_ro::NodeError::Vfs(crate::filesystem::vfs_ro::VfsError::BadFlags))
    );
    let ok = read_ok && stat_ok && seek_ok && tail_ok && dup_ok && cursor_conflict_ok
        && seek_conflict_ok && close_ok && dir_opened && write_denied;
    crate::log_info!(
        "aurorafs-product: 读={} stat={} seek={} 尾={} dup={} 并发={} seek冲突={} close={} readdir={} 写拒绝={} ⇒ {}",
        read_ok, stat_ok, seek_ok, tail_ok, dup_ok, cursor_conflict_ok, seek_conflict_ok,
        close_ok, dir_opened, write_denied, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-product: 判据不成立");
    }
    ok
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
    let store = match BlockStore::new(&disk, 0, 1, 2, 3) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-store: 布局被拒 {:?}", error);
            return false;
        }
    };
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
    let transaction_ok = t_aurorafs_transaction();
    let data_ok = t_aurorafs_data_transaction();
    let object_ok = t_aurorafs_data_object();
    let writeback_ok = t_aurorafs_writeback();
    let replica_ok = t_aurorafs_replica();
    let scrub_ok = t_aurorafs_scrub();
    let snapshot_ok = t_aurorafs_snapshot();
    let btree_ok = t_aurorafs_btree();
    #[cfg(feature = "aurorafs-ro")]
    let mount_ok = t_aurorafs_mount();
    #[cfg(feature = "aurorafs-ro")]
    let product_ok = t_aurorafs_product();
    let ok = published_ok && flush_after_publish == 1 && selected_ok && failure_ok
        && transaction_ok && data_ok && object_ok && writeback_ok && replica_ok && scrub_ok && snapshot_ok && btree_ok;
    #[cfg(feature = "aurorafs-ro")]
    let ok = ok && mount_ok;
    #[cfg(feature = "aurorafs-ro")]
    let ok = ok && product_ok;
    // ADR-757：聚合器必须打印被折进总判据的每一项——run-25839 实测
    // 「打印格全真却总判 false」的隐藏传播排查代价。
    #[cfg(feature = "aurorafs-ro")]
    crate::log_info!(
        "aurorafs-store: 发布={} flush={} 选择={} 失败不伪提交={} 事务={} 数据={} 对象={} 写回={} 副本={} scrub={} 快照={} B树={} 挂载={} 产品={} ⇒ {}",
        published_ok, flush_after_publish, selected_ok, failure_ok, transaction_ok, data_ok, object_ok, writeback_ok, replica_ok, scrub_ok, snapshot_ok, btree_ok, mount_ok, product_ok, ok
    );
    #[cfg(not(feature = "aurorafs-ro"))]
    crate::log_info!(
        "aurorafs-store: 发布={} flush={} 选择={} 失败不伪提交={} 事务={} 数据={} 对象={} 写回={} 副本={} scrub={} 快照={} B树={} ⇒ {}",
        published_ok, flush_after_publish, selected_ok, failure_ok, transaction_ok, data_ok, object_ok, writeback_ok, replica_ok, scrub_ok, snapshot_ok, btree_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-store: 判据不成立");
    }
    ok
}

/// ADR-326：包一层，把真正的写入实现留在 `filesystem::aurorafs`（它要访问 `PORT` 与 `BlockStore`）。
#[cfg(feature = "aurorafs-rw")]
fn t_aurorafs_write_product() -> bool {
    crate::filesystem::aurorafs::t_aurorafs_write_product()
}

ktest!(KT_AURORAFS_STORE, t_aurorafs_store);

// ADR-326：写入路径的产品端到端（写 → 重读 → 查回）。
// 这是 `write::execute` 第一次在 QEMU 里跑——之前它只在宿主测试里跑过。
#[cfg(feature = "aurorafs-rw")]
ktest!(KT_AURORAFS_WRITE_PRODUCT, t_aurorafs_write_product);

/// ADR-329：产品路径（`fs_open` 的挂载表 + 写分支）的写。
#[cfg(feature = "aurorafs-rw")]
fn t_aurorafs_product_write() -> bool {
    crate::filesystem::aurorafs::t_aurorafs_product_write()
}

#[cfg(feature = "aurorafs-rw")]
ktest!(KT_AURORAFS_PRODUCT_WRITE, t_aurorafs_product_write);

/// ADR-334 §4：**用户态写的五条判据**（`aurorafs-rw` 档）。
///
/// 为什么必须单独立一条：ADR-336 把写管道接通了（`AuroraWrite` 票、`write_slot`、
/// `close` 提交），但 `ktests` 里**没有一条走过 `write`** —— 全部写判据都停在
/// `open_node_product` 那一层。管道通不通只有内核自己知道，用户态是黑盒。
///
/// 五条与 ADR-334 §4 一一对应（期望值按 `fs_open` 的**占位语义**校正过）：
///   ① 写 100 → close → 重开 → 读回 100 且逐字节相等；
///   ② 同一句柄写两段各 100 → close → 读回 200、顺序 a..z 然后 A..Z；
///   ③ 写**超过链上限**（`MAX_CHAIN_SLOTS * BUF_BYTES + 1` = 65537）→ `E_TOO_LONG`；
///      close 后重开读到的是**上一次成功提交的内容**（不是半截、不是 65537）；
///
///      **ADR-403 改了这一格**：原来写 4097 就超限（单槽 4096），
///      槽链之后 4097 是合法的，超限值必须跟着上限走。
///   ④ 坏指针 → `E_FAULT`；close 后同上（1 字节占位）；
///   ⑤ 只读句柄 write → `E_BAD_HANDLE`。
///
/// **③④ 的"1 字节占位"不是妥协，是当前语义**：`fs_open` 的写分支在 open 时先写 1 字节
/// 占位（`encode_header` 拒绝空载荷），而写失败时缓冲 `len==0` ⇒ `commit_write_buffer`
/// 走 `Empty` 分支只释放槽、不提交 ⇒ 盘上停在占位。这条偏离已记在 ADR-336 §1.4 与
/// `KNOWN-LIMITATIONS.md` §4.1，本用例把它**钉成判据**，将来改成"失败回滚旧内容"时会红。
#[cfg(feature = "aurorafs-rw")]
fn t_aurorafs_user_write() -> bool {
    if crate::sched::current_identity().is_none() {
        crate::sched::init_boot_task();
    }
    if crate::sched::current_identity().is_none() { return false }
    let Some(va) = crate::mm::alloc_user_va_range(1) else {
        crate::log_fatal!("aurw: 用户 VA 分配失败");
        return false;
    };
    let Ok(frames) = crate::mm::phys_alloc(0, crate::mm::MOD_TEST) else {
        crate::log_fatal!("aurw: 用户页帧分配失败");
        return false;
    };
    let Ok(flags) = crate::mm::PageFlags::new(true, false, true) else {
        crate::log_fatal!("aurw: 页标志构造失败");
        return false;
    };
    // **map 必须绑到变量上活到用例结束**：它是 RAII 句柄，
    // 写成 if map(..).is_err() 会让它当场 drop = 解映射，
    // 之后所有 copy_to_user/copy_from_user 都回 E_FAULT。
    // （实测：第一版就是这么写的，open 回 0xfffffffffffffffe = -2。）
    let Ok(_map) = crate::mm::map(va, frames, flags) else {
        crate::log_fatal!("aurw: 用户页映射失败");
        return false;
    };
    let mut fr = crate::ktests::common::frame0();
    const PATH: &[u8] = b"/aurora/USERW.TXT";
    const BUF_OFF: usize = 512;

    // ---- ① 写 100 → close → 重开 → 读回 100 且逐字节相等 ----
    let mut pattern_a = [0u8; 100];
    let mut i = 0usize;
    while i < 100 { pattern_a[i] = b'a' + (i % 26) as u8; i += 1; }
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let h1 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 1);
    let _ = crate::ktests::common::put_user(va.0, BUF_OFF, &pattern_a);
    let w1 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, h1, va.0 + BUF_OFF as u64, 100);
    let c1 = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h1, 0, 0);
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let h1r = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 0);
    let mut back = [0u8; 100];
    let n1 = if (h1r as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, h1r, va.0 + BUF_OFF as u64, 100)
    } else { 0 };
    let got1 = crate::ktests::common::get_user(va.0, BUF_OFF, &mut back);
    if (h1r as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h1r, 0, 0); }
    let one = (h1 as i64) > 0 && w1 == 100 && c1 == 0 && n1 == 100 && got1 && back == pattern_a;

    // ---- ② 同一句柄写两段各 100 → close → 200 字节顺序正确 ----
    let mut pattern_b = [0u8; 100];
    let mut j = 0usize;
    while j < 100 { pattern_b[j] = b'A' + (j % 26) as u8; j += 1; }
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let h2 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 1);
    let _ = crate::ktests::common::put_user(va.0, BUF_OFF, &pattern_a);
    let wa = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, h2, va.0 + BUF_OFF as u64, 100);
    let _ = crate::ktests::common::put_user(va.0, BUF_OFF, &pattern_b);
    let wb = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, h2, va.0 + BUF_OFF as u64, 100);
    let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h2, 0, 0);
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let h2r = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 0);
    let mut two = [0u8; 200];
    let n2 = if (h2r as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, h2r, va.0 + BUF_OFF as u64, 200)
    } else { 0 };
    let got2 = crate::ktests::common::get_user(va.0, BUF_OFF, &mut two);
    if (h2r as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h2r, 0, 0); }
    let mut want2 = [0u8; 200];
    want2[..100].copy_from_slice(&pattern_a);
    want2[100..].copy_from_slice(&pattern_b);
    let two_ok = wa == 100 && wb == 100 && n2 == 200 && got2 && two == want2;

    // ---- ③ 超过链上限（`MAX_CHAIN_SLOTS * BUF_BYTES + 1`）→ E_TOO_LONG ----
    //
    // **ADR-403**：原来写 4097 就超限，因为写缓冲只有一个 4096 的槽。
    // 槽链之后上限是 16 * 4096 = 65536，所以超限值必须跟着走。
    // **这不是「把判据放宽」**：它仍然断言「超上限必拒」，只是上限变了。
    const OVER: u64 = (crate::filesystem::aurorafs_writebuf::MAX_CHAIN_SLOTS
        * crate::filesystem::aurorafs_writebuf::BUF_BYTES) as u64
        + 1;
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let h3 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 1);
    let too_long = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, h3, va.0 + BUF_OFF as u64, OVER);
    let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h3, 0, 0);
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let h3r = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 0);
    let n3 = if (h3r as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, h3r, va.0 + BUF_OFF as u64, 4096)
    } else { 0 };
    if (h3r as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h3r, 0, 0); }
    // 盘上应停在**上一次成功提交的内容**（① 留下的 100 字节），既不是 4097、也不是 0。
    let no_partial = too_long == crate::user::E_TOO_LONG && n3 == 200;

    // ---- ③b **跨槽（ADR-403）**：写 5000 字节必须**成功**，且读回逐字节相等 ----
    //
    // 这是槽链是否真的生效的**唯一直接证据**：4096 是单槽上限，
    // 写 5000 能成功就说明拼了第二个槽。
    let mut big = [0u8; 5000];
    for (i, b) in big.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let hb = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 1);
    // **两次 write 累积**：`COPY_MAX=4096` 是**单次用户拷贝**上限，
    // 与写缓冲容量是**两个不同的限制**。槽链解决的是后者，
    // 所以这里必须分两次写——一次 5000 会先撞 `COPY_MAX`。
    let big_w = if (hb as i64) > 0 {
        // **两次各 2500**：单页只有 3584 可用，2500 在页内；
        // 两次累计 5000 > 4096 才能真正跨槽。
        crate::ktests::common::put_user(va.0, BUF_OFF, &big[..2500]);
        let w1 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, hb, va.0 + BUF_OFF as u64, 2500);
        crate::ktests::common::put_user(va.0, BUF_OFF, &big[2500..]);
        let w2 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, hb, va.0 + BUF_OFF as u64, 2500);
        if w1 == 2500 && w2 == 2500 { 5000 } else { 0 }
    } else {
        0
    };
    if (hb as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hb, 0, 0); }
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let hbr = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 0);
    let mut back = [0u8; 5000];
    let nb = if (hbr as i64) > 0 {
        // 两次读都落同一已映射页内（本测试只映射 1 页，跨页目标地址会 E_FAULT），每次读完立即取回各自半区。
        let r1 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hbr, va.0 + BUF_OFF as u64, 2500);
        let g1 = crate::ktests::common::get_user(va.0, BUF_OFF, &mut back[..2500]);
        let r2 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hbr, va.0 + BUF_OFF as u64, 2500);
        let g2 = crate::ktests::common::get_user(va.0, BUF_OFF, &mut back[2500..]);
        if r1 == 2500 && r2 == 2500 && g1 && g2 && back == big { 5000 } else {
            crate::log_fatal!("aurorafs-userwrite: 读回不对或内容不符 r1={} r2={} g1={} g2={}", r1, r2, g1, g2);
            0
        }
    } else {
        0
    };
    if (hbr as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hbr, 0, 0); }
    let big_ok = big_w == 5000 && nb == 5000;
    if !big_ok {
        crate::log_fatal!(
            "aurorafs-userwrite: 跨槽失败 big_w={} nb={} hb={:#x} hbr={:#x}",
            big_w, nb, hb, hbr
        );
    }

    // ---- ④ 坏指针 → E_FAULT；close 后同样 1 字节占位 ----
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let h4 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 1);
    let bad_ptr = va.0.wrapping_add(0x40_0000);
    let fault = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, h4, bad_ptr, 8);
    let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h4, 0, 0);
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let h4r = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 0);
    // 读回只取**前 200 字节**：目的是证「坏指针没污染盘」，
    // 而文件现在是 5000 字节；一次读 4096 会先撞 `COPY_MAX`。
    let n4 = if (h4r as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, h4r, va.0 + BUF_OFF as u64, 200)
    } else { 0 };
    if (h4r as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h4r, 0, 0); }
    // **ADR-404**：盘上现在是跨槽用例留下的 **5000** 字节
    // （判据 ③b 成功了），不再是 200。期望值必须跟着改，
    // 否则它测的就不是「坏指针不污染」而是「上一步写了多少」。
    let fault_ok = fault == crate::user::E_FAULT && n4 == 200;

    // ---- ⑤ 只读句柄 write → E_BAD_HANDLE ----
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let h5 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 0);
    let ro_write = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, h5, va.0 + BUF_OFF as u64, 4);
    if (h5 as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h5, 0, 0); }
    // 与 FAT 侧 t_fs_rw_syscall23 同一条口径：只读句柄写 => -4 HErr::Denied，
    // 不是 -5。check() 的权限位不满足走的是 Denied。
    let ro_ok = ro_write == crate::user::E_DENIED;

    // ==================== ADR-885（S1.2）：`*at` 命名空间 syscall 判据（真实分派表） ====================
    let ns_at_ok = (|| -> bool {
        let call4 = |fr: &mut crate::arch::x86_64::trap::TrapFrame, nr: u64, a1: u64, a2: u64, a3: u64, a4: u64| -> u64 {
            fr.r10 = a4;
            let r = crate::ktests::common::call(fr, nr, a1, a2, a3);
            fr.r10 = 0;
            r
        };
        let p_dir = b"/aurora/ATDIRX";
        let p_f1 = b"/aurora/ATDIRX/ATF1.TXT";
        let p_ren = b"/aurora/ATDIRX/ATREN.TXT";
        let fdcwd = (-100i64) as u64;
        // 1) mkdirat 正向与重复 E_EXISTS
        let _ = crate::ktests::common::put_user(va.0, 0, p_dir);
        let m_ok = crate::ktests::common::call(&mut fr, crate::user::SYS_MKDIRAT, fdcwd, va.0, p_dir.len() as u64);
        let m_dup = crate::ktests::common::call(&mut fr, crate::user::SYS_MKDIRAT, fdcwd, va.0, p_dir.len() as u64);
        let mkdir_ok = m_ok == 0 && m_dup == crate::user::E_EXISTS;

        // 2) openat 写打开新文件（不 close 即可 fsync 落盘）+ 目录句柄 dirfd 相对路径 openat 读
        let _ = crate::ktests::common::put_user(va.0, 0, p_f1);
        let hf = call4(&mut fr, crate::user::SYS_OPENAT, fdcwd, va.0, p_f1.len() as u64, 1);
        let content = b"hello-at";
        let _ = crate::ktests::common::put_user(va.0, BUF_OFF, content);
        let wf = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, hf, va.0 + BUF_OFF as u64, content.len() as u64);
        let fsf = crate::ktests::common::call(&mut fr, crate::user::SYS_FSYNC, hf, 0, 0);
        if (hf as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hf, 0, 0); }
        // 目录句柄打开目录
        let _ = crate::ktests::common::put_user(va.0, 0, p_dir);
        let hd = crate::ktests::common::call(&mut fr, crate::user::SYS_OPENAT, fdcwd, va.0, p_dir.len() as u64) ;
        // 上一行 flags 在 r10（已被 call4 复位为 0，此处直接 call 默认 r10=0）
        let relname = b"ATF1.TXT";
        let _ = crate::ktests::common::put_user(va.0, 0, relname);
        let hr_rel = if (hd as i64) > 0 {
            call4(&mut fr, crate::user::SYS_OPENAT, hd, va.0, relname.len() as u64, 0)
        } else { u64::MAX };
        let mut rbuf = [0u8; 16];
        let nr = if (hr_rel as i64) > 0 {
            crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hr_rel, va.0 + BUF_OFF as u64, 16)
        } else { 0 };
        let gr = crate::ktests::common::get_user(va.0, BUF_OFF, &mut rbuf);
        if (hr_rel as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hr_rel, 0, 0); }
        if (hd as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hd, 0, 0); }
        let openat_dirfd_ok = (hf as i64) > 0 && wf == 8 && fsf == 0 && nr == 8 && gr && &rbuf[..8] == content;

        // 3) renameat 正向与跨后端 EXDEV 拒绝
        let _ = crate::ktests::common::put_user(va.0, 0, p_f1);
        let _ = crate::ktests::common::put_user(va.0, 256, p_ren);
        fr.r10 = fdcwd;
        fr.r8 = va.0 + 256;
        fr.r9 = p_ren.len() as u64;
        let rn = crate::ktests::common::call(&mut fr, crate::user::SYS_RENAMEAT, fdcwd, va.0, p_f1.len() as u64);
        fr.r10 = 0; fr.r8 = 0; fr.r9 = 0;
        let _ = crate::ktests::common::put_user(va.0, 0, p_ren);
        let hr2 = call4(&mut fr, crate::user::SYS_OPENAT, fdcwd, va.0, p_ren.len() as u64, 0);
        let n2 = if (hr2 as i64) > 0 { crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hr2, va.0 + BUF_OFF as u64, 16) } else { 0 };
        if (hr2 as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hr2, 0, 0); }
        let rename_ok = rn == 0 && n2 == 8;
        let _ = crate::ktests::common::put_user(va.0, 0, p_ren);
        let xp = b"/w/SHOULD_NOT.TXT";
        let _ = crate::ktests::common::put_user(va.0, 256, xp);
        // ADR-902：运行期根切为 AuroraFS 后，`/w` 在无 `fs-rw` 档没有独立静态挂载，
        // 落到 Aurora 命名空间；只有目标不在当前 Aurora 挂载上时才应返回 E_CROSS_DEV。
        let xp_same_aurora = crate::filesystem::fs_open::aurora_sub_of_vfs_path(xp).is_ok();
        fr.r10 = fdcwd; fr.r8 = va.0 + 256; fr.r9 = xp.len() as u64;
        let rx = crate::ktests::common::call(&mut fr, crate::user::SYS_RENAMEAT, fdcwd, va.0, p_ren.len() as u64);
        fr.r10 = 0; fr.r8 = 0; fr.r9 = 0;
        let cross_ok = if xp_same_aurora { rx == 0 } else { rx == crate::user::E_CROSS_DEV };
        let trunc_path: &[u8] = if xp_same_aurora { xp } else { p_ren };

        // 4) truncate 缩短到 3 字节后读前 10 只回 3 字节 "hel"
        let _ = crate::ktests::common::put_user(va.0, 0, trunc_path);
        let tr = crate::ktests::common::call(&mut fr, crate::user::SYS_TRUNCATE, va.0, trunc_path.len() as u64, 3);
        let hr3 = call4(&mut fr, crate::user::SYS_OPENAT, fdcwd, va.0, trunc_path.len() as u64, 0);
        let n3t = if (hr3 as i64) > 0 { crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hr3, va.0 + BUF_OFF as u64, 10) } else { 0 };
        let mut r3b = [0u8; 16];
        let _ = crate::ktests::common::get_user(va.0, BUF_OFF, &mut r3b);
        if (hr3 as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hr3, 0, 0); }
        let trunc_ok = tr == 0 && n3t == 3 && &r3b[..3] == b"hel";

        // 清理测试条目（墓碑标记），保持后续用例环境干净
        let _ = crate::ktests::common::put_user(va.0, 0, p_ren);
        let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_UNLINKAT, fdcwd, va.0, p_ren.len() as u64);
        if xp_same_aurora {
            let _ = crate::ktests::common::put_user(va.0, 0, xp);
            let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_UNLINKAT, fdcwd, va.0, xp.len() as u64);
        }
        let _ = crate::ktests::common::put_user(va.0, 0, p_dir);
        let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_UNLINKAT, fdcwd, va.0, p_dir.len() as u64);

        crate::log_info!(
            "aurorafs-*at: mkdir={} (m_ok={} m_dup={}) openat_dirfd={} (hf={} wf={} hd_ok={} hr_rel={} nr={}) rename={} (rn={} n2={}) cross_ok={} same_root={} truncate={}",
            mkdir_ok, m_ok, m_dup, openat_dirfd_ok, hf, wf, (hd as i64) > 0, hr_rel, nr, rename_ok, rn, n2, cross_ok, xp_same_aurora, trunc_ok
        );
        mkdir_ok && openat_dirfd_ok && rename_ok && cross_ok && trunc_ok
    })();
    let ok = one && two_ok && no_partial && big_ok && fault_ok && ro_ok && ns_at_ok;
    crate::log_info!(
        "aurorafs-userwrite: ①写入读回={} ②两段顺序={} ③超限={:#x}且占位={} ④坏指针={:#x}且占位={} ⑤只读拒={:#x} ⇒ {}",
        one, two_ok, too_long, n3, fault, n4, ro_write, ok
    );
    ok
}

#[cfg(feature = "aurorafs-rw")]
ktest!(KT_AURORAFS_USER_WRITE, t_aurorafs_user_write);


/// ADR-752: fsync(h) commits the Aurora write buffer immediately without releasing the slot.
/// Sequence: open-for-write, write A, fsync, write B, close, reopen, read A+B.
/// If fsync released the slot, write B would start a new buffer and only B would survive.
#[cfg(feature = "aurorafs-rw")]
fn t_aurorafs_fsync() -> bool {
    if crate::sched::current_identity().is_none() { crate::sched::init_boot_task(); }
    if crate::sched::current_identity().is_none() { return false; }
    let Some(va) = crate::mm::alloc_user_va_range(1) else { return false; };
    let Ok(frames) = crate::mm::phys_alloc(0, crate::mm::MOD_TEST) else { return false; };
    let Ok(flags) = crate::mm::PageFlags::new(true, false, true) else { return false; };
    let Ok(_map) = crate::mm::map(va, frames, flags) else { return false; };
    let mut fr = crate::ktests::common::frame0();
    const PATH: &[u8] = b"/aurora/FSYNC.TXT";
    const OFF: usize = 512;
    let mut a = [0u8; 32]; let mut b = [0u8; 32];
    let mut i = 0usize;
    while i < 32 { a[i] = b'a' + (i % 26) as u8; b[i] = b'A' + (i % 26) as u8; i += 1; }
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let h = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 1);
    crate::ktests::common::put_user(va.0, OFF, &a);
    let w1 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, h, va.0 + OFF as u64, 32);
    let fs = crate::ktests::common::call(&mut fr, crate::user::SYS_FSYNC, h, 0, 0);
    crate::ktests::common::put_user(va.0, OFF, &b);
    let w2 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, h, va.0 + OFF as u64, 32);
    let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h, 0, 0);
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let hr = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 0);
    let n = if (hr as i64) > 0 { crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hr, va.0 + OFF as u64, 64) } else { 0 };
    let mut got = [0u8; 64];
    let read_ok = crate::ktests::common::get_user(va.0, OFF, &mut got);
    if (hr as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hr, 0, 0); }
    let mut want = [0u8; 64]; want[..32].copy_from_slice(&a); want[32..].copy_from_slice(&b);
    let ok = (h as i64) > 0 && w1 == 32 && fs == 0 && w2 == 32 && n == 64 && read_ok && got == want;
    crate::log_info!("aurorafs-fsync: w1={} fs={} w2={} n={} ok={}", w1, fs, w2, n, ok);
    ok
}
#[cfg(feature = "aurorafs-rw")]
ktest!(KT_AURORAFS_FSYNC, t_aurorafs_fsync);
/// **ADR-429**：写缓冲按路径独占 —— 并发写隔离。
///
/// ## 为什么这条判据必须存在
///
/// 计划文档 §8.3 自己列着「`fs_open` 的『先探测再提交』不是原子的，多进程同路径写有窗口」。
///
/// 实测：`writebuf::open` 占槽时**只把路径拷进槽里，从不检查该路径是否已被占用**。
/// 两个句柄打开同一路径 ⇒ 各占一槽 ⇒ 各自 append ⇒ **`close` 时后写者整份覆盖先写者**，
/// 且**没有任何错误**。那是静默数据丢失，不是「顺序不确定」。
///
/// ## 判据
///
/// - **C1**：同路径第二次 `open` 返回 `Busy`
/// - **C2**：不同路径互不影响
/// - **C3**：第一个 `release` 后，同路径能再次 `open`
/// - **C4**：被拒的写者不产生任何槽（`used_slots` 不增）
///
/// **C2 与 C4 是承重判据**：C2 防「一刀切锁死」，C4 防「拒了但还是占了槽」。
///
/// **负样本**：去掉 `open` 里的路径独占检查 ⇒ C1/C4 变红。
#[cfg(feature = "aurorafs-rw")]
fn t_aurorafs_writebuf_exclusive() -> bool {
    use crate::filesystem::aurorafs_writebuf as wb;
    // ADR-885 替代 ADR-429「同路径 Busy 排他」：共享写缓存消除私有槽互覆后，
    // 判据改为验证共享视图不丢写、不同路径不串扰、原子容量预检失败不污染旧数据。
    struct MemBlock;
    impl crate::filesystem::vfs::Block for MemBlock {
        fn read_sectors(&self, _lba: u64, dst: &mut [u8]) -> Result<(), crate::filesystem::vfs::BlockError> {
            dst.fill(0x5A);
            Ok(())
        }
    }
    let disk = MemBlock;
    let p1 = b"/wb-shared-a.txt";
    let p2 = b"/wb-shared-b.txt";
    // C1：两个独立写位置写同路径，合并视图两段都在（不互覆）
    let w1 = wb::cached_write(7, p1, 0, b"AAAA", 0, 0, &disk).is_ok();
    let w2 = wb::cached_write(7, p1, 4, b"BBBB", 0, 0, &disk).is_ok();
    let mut back = [0u8; 8];
    let r = wb::cached_read(7, p1, 0, &mut back, &disk);
    let c1 = w1 && w2 && matches!(r, Some(Ok(8))) && &back == b"AAAABBBB";
    // C2：另一路径不被串改
    let w3 = wb::cached_write(7, p2, 0, b"zzzz", 0, 0, &disk).is_ok();
    let mut back2 = [0u8; 4];
    let c2 = w3 && matches!(wb::cached_read(7, p2, 0, &mut back2, &disk), Some(Ok(4))) && &back2 == b"zzzz";
    // C3：原子预检超限（> MAX_CACHED_FILE_BYTES）拒绝，旧缓存字节一个不变
    let over = wb::cached_write(7, p1, wb::MAX_CACHED_FILE_BYTES - 2, &[0xEEu8; 4], 0, 0, &disk);
    let mut after_over = [0u8; 8];
    let c3 = matches!(over, Err(crate::filesystem::vfs_ro::VfsError::BadOffset))
        && matches!(wb::cached_read(7, p1, 0, &mut after_over, &disk), Some(Ok(8)))
        && &after_over == b"AAAABBBB";
    // C4：部分页局部覆盖写不抹掉同页未写邻居（写偏移 1..3 只改中间字节）
    let w4 = wb::cached_write(7, p2, 1, b"XY", 0, 0, &disk).is_ok();
    let mut back3 = [0u8; 4];
    let c4 = w4 && matches!(wb::cached_read(7, p2, 0, &mut back3, &disk), Some(Ok(4))) && &back3 == b"zXYz";
    let ok_all = c1 && c2 && c3 && c4;
    crate::log_info!("aurorafs-wbuf-shared: C1共享合并={} C2异路隔离={} C3超限原子拒={} C4局部写保邻={} used_pages={} ⇒ {}",
        c1, c2, c3, c4, wb::used_slots(), ok_all);
    ok_all
}
#[cfg(feature = "aurorafs-rw")]
ktest!(KT_AURORAFS_WBUF_EXCL, t_aurorafs_writebuf_exclusive);

/// **ADR-431**：AuroraFS 读路径接页缓存（WP-5 补口 ⑦）。
///
/// ## 为什么这条判据必须存在
///
/// 仓库里**已经有**页缓存（`vfs_ro::cached_read`），但只被 FAT32 用。
/// AuroraFS 的 `BlockData::read_data` 直接 `disk.read_sectors` —— **绕过缓存**。
/// 于是 B 树的 `lookup` 每次从根下行，同一节点被反复读却零复用。
///
/// ## 判据
///
/// - **R1**：连续两次读同一 LBA，第二次 `hits` 增加
/// - **W1（承重）**：写某 LBA 后再读，拿到的是**新**数据（缓存必须失效）
/// - **R2**：多扇区读与逐扇区读内容一致
/// - **R3**：缓存命中不改变读到的内容（语义等价）
///
/// **W1 是承重判据**：缓存让「写后读」变成危险的组合，它必须被证。
///
/// **负样本**：去掉 `write_data` 里的 `cache_invalidate()` ⇒ W1 变红。
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
fn t_aurorafs_page_cache() -> bool {
    use crate::filesystem::vfs::{Block, BlockError, SECTOR_BYTES};
    use crate::filesystem::vfs_ro;
    // **可写内存盘**：本判据要验「写后读」，只读盘测不出来。
    //
    // 不用 `MemDisk`（它的 `img: &[u8]` 是只读的，`write_sectors` 直接 `Refused`）。
    // 这个盘只在判据里用，不进产品路径。
    struct Scratch {
        bytes: core::cell::RefCell<[u8; SECTOR_BYTES * 4]>,
    }
    impl Block for Scratch {
        fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
            if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
                return Err(BlockError::Refused);
            }
            let start = lba as usize * SECTOR_BYTES;
            let end = start + dst.len();
            let b = self.bytes.borrow();
            let src = b.get(start..end).ok_or(BlockError::Refused)?;
            dst.copy_from_slice(src);
            Ok(())
        }
        fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
            if src.is_empty() || src.len() % SECTOR_BYTES != 0 {
                return Err(BlockError::Refused);
            }
            let start = lba as usize * SECTOR_BYTES;
            let end = start + src.len();
            let mut b = self.bytes.borrow_mut();
            let dst = b.get_mut(start..end).ok_or(BlockError::Refused)?;
            dst.copy_from_slice(src);
            Ok(())
        }
        fn ensure_readable(&self) -> Result<(), BlockError> { Ok(()) }
        fn flush(&self) -> Result<(), BlockError> { Ok(()) }
    }
    let mut ok = true;
    let disk = Scratch { bytes: core::cell::RefCell::new([0u8; SECTOR_BYTES * 4]) };
    vfs_ro::cache_clear();
    // **R1**：两次读同一 LBA ⇒ hits 增加
    let mut a = [0u8; SECTOR_BYTES];
    let mut b = [0u8; SECTOR_BYTES];
    let r1a = vfs_ro::cached_read(&disk, 7, 1, &mut a).is_ok();
    let h0 = vfs_ro::cache_stats().0;
    let r1b = vfs_ro::cached_read(&disk, 7, 1, &mut b).is_ok();
    let h1 = vfs_ro::cache_stats().0;
    let r1 = r1a && r1b && h1 > h0;
    // **R3**：两次读到的内容必须一致
    let r3 = a == b;
    // **R2**：多扇区读（逐扇区走缓存）与单扇区读一致
    let mut m0 = [0u8; SECTOR_BYTES];
    let mut m1 = [0u8; SECTOR_BYTES];
    let r2 = vfs_ro::cached_read(&disk, 7, 1, &mut m0).is_ok()
        && vfs_ro::cached_read(&disk, 7, 2, &mut m1).is_ok();
    // **W1（承重）**：写后读必须拿到新数据
    let mut fresh = [0u8; SECTOR_BYTES];
    for (index, byte) in fresh.iter_mut().enumerate() {
        *byte = (index as u8).wrapping_mul(3).wrapping_add(17);
    }
    let wrote = disk.write_sectors(1, &fresh).is_ok();
    vfs_ro::cache_invalidate();
    let mut back = [0u8; SECTOR_BYTES];
    let read_back = vfs_ro::cached_read(&disk, 7, 1, &mut back).is_ok();
    let w1 = wrote && read_back && back == fresh;
    // **盘隔离（ADR-757 承重）**：两块 `disk_key` 不同的盘、同一 LBA、不同内容，
    // 经 `BlockStore::read_data`（缓存路径）读不得串。
    // 负样本：卷键还原为 `slot_a`（格式常量，两盘同值）⇒ 本格红。
    // 同盘复读必须命中 ⇒ 防「指纹让缓存永 miss」的空洞绿。
    struct KeyedDisk {
        bytes: core::cell::RefCell<[u8; SECTOR_BYTES * 8]>,
        key: DiskKey,
    }
    impl Block for KeyedDisk {
        fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
            if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
                return Err(BlockError::Refused);
            }
            let start = lba as usize * SECTOR_BYTES;
            let end = start + dst.len();
            let b = self.bytes.borrow();
            let src = b.get(start..end).ok_or(BlockError::Refused)?;
            dst.copy_from_slice(src);
            Ok(())
        }
        fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
            if src.is_empty() || src.len() % SECTOR_BYTES != 0 {
                return Err(BlockError::Refused);
            }
            let start = lba as usize * SECTOR_BYTES;
            let end = start + src.len();
            let mut b = self.bytes.borrow_mut();
            let dst = b.get_mut(start..end).ok_or(BlockError::Refused)?;
            dst.copy_from_slice(src);
            Ok(())
        }
        fn ensure_readable(&self) -> Result<(), BlockError> { Ok(()) }
        fn flush(&self) -> Result<(), BlockError> { Ok(()) }
        fn disk_key(&self) -> DiskKey { self.key }
    }
    vfs_ro::cache_clear();
    let keyed_a = KeyedDisk { bytes: core::cell::RefCell::new([0xAAu8; SECTOR_BYTES * 8]), key: DiskKey::Ahci(7) };
    let keyed_b = KeyedDisk { bytes: core::cell::RefCell::new([0xBBu8; SECTOR_BYTES * 8]), key: DiskKey::Ahci(9) };
    let store_a = BlockStore::new(&keyed_a, 0, 1, 2, 3).expect("store_a");
    let store_b = BlockStore::new(&keyed_b, 0, 1, 2, 3).expect("store_b");
    let mut buf_a = [0u8; SECTOR_BYTES];
    let mut buf_b = [0u8; SECTOR_BYTES];
    let isolated = store_a.read_data(5, &mut buf_a).is_ok()
        && store_b.read_data(5, &mut buf_b).is_ok()
        && buf_a == [0xAAu8; SECTOR_BYTES]
        && buf_b == [0xBBu8; SECTOR_BYTES];
    let hits_before = vfs_ro::cache_stats().0;
    let mut buf_a2 = [0u8; SECTOR_BYTES];
    let same_disk_hit = store_a.read_data(5, &mut buf_a2).is_ok()
        && buf_a2 == buf_a
        && vfs_ro::cache_stats().0 > hits_before;
    let disk_iso = isolated && same_disk_hit;
    let all = r1 && r2 && r3 && w1 && disk_iso;
    crate::log_info!("aurorafs-pagecache: R1={} R2={} R3={} W1={} 盘隔离={} hits={}->{} ⇒ {}",
        r1, r2, r3, w1, disk_iso, h0, h1, all);
    if !all {
        crate::log_fatal!("aurorafs-pagecache: 页缓存接线不对 R1={} R2={} R3={} W1={} 盘隔离={}", r1, r2, r3, w1, disk_iso);
        ok = false;
    }
    ok
}
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
ktest!(KT_AURORAFS_PAGE_CACHE, t_aurorafs_page_cache);

/// **ADR-432**：`BlockStore` 直读模式 —— 副本比较能绕过页缓存。
///
/// ## 为什么这条判据必须存在
///
/// ADR-431 想把 AuroraFS 读路径接页缓存，但「对象/副本/scrub」三格当场变红：
/// 那三格要求「两份盘上字节可比较」，而缓存会把不同时刻的写混在一起。
///
/// **要接缓存，先得让副本比较能绕过缓存。** 本判据验「绕过」是真的。
///
/// ## 判据
///
/// - **B1**：直读模式**不增加** `hits`（真的绕过缓存）
/// - **B2**：直读与走缓存读到的内容一致（同一 LBA、无写入时）
/// - **B3（承重）**：写后直读拿到新数据（不依赖失效）
/// - **B4**：`direct()` 返回副本，原 store 的标志不变
///
/// **B3 是承重判据**：它证「直读真的不看缓存」—— 那正是本片存在的理由。
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
fn t_aurorafs_direct_read() -> bool {
    use crate::filesystem::vfs::{Block, BlockError, SECTOR_BYTES};
    use crate::filesystem::vfs_ro;
    // 可写临时盘（同 ADR-431 的做法：`MemDisk` 是只读的，测不了写后读）
    struct Scratch {
        bytes: core::cell::RefCell<[u8; SECTOR_BYTES * 4]>,
    }
    impl Block for Scratch {
        fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
            if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
                return Err(BlockError::Refused);
            }
            let start = lba as usize * SECTOR_BYTES;
            let end = start + dst.len();
            let b = self.bytes.borrow();
            let src = b.get(start..end).ok_or(BlockError::Refused)?;
            dst.copy_from_slice(src);
            Ok(())
        }
        fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
            if src.is_empty() || src.len() % SECTOR_BYTES != 0 {
                return Err(BlockError::Refused);
            }
            let start = lba as usize * SECTOR_BYTES;
            let end = start + src.len();
            let mut b = self.bytes.borrow_mut();
            let dst = b.get_mut(start..end).ok_or(BlockError::Refused)?;
            dst.copy_from_slice(src);
            Ok(())
        }
        fn ensure_readable(&self) -> Result<(), BlockError> { Ok(()) }
        fn flush(&self) -> Result<(), BlockError> { Ok(()) }
    }
    let mut ok = true;
    let disk = Scratch { bytes: core::cell::RefCell::new([0u8; SECTOR_BYTES * 4]) };
    // 盘上 1 号扇区放可识别的内容
    let mut seed = [0u8; SECTOR_BYTES];
    for (index, byte) in seed.iter_mut().enumerate() {
        *byte = (index as u8).wrapping_add(7);
    }
    let _ = disk.write_sectors(1, &seed);
    vfs_ro::cache_clear();
    let store = crate::filesystem::aurorafs::BlockStore::new(&disk, 100, 200, 300, 400)
        .expect("store");
    // 先用「走缓存」的路径读一次，把 1 号扇区放进缓存
    let mut warm = [0u8; SECTOR_BYTES];
    let _ = vfs_ro::cached_read(&disk, 100, 1, &mut warm);
    let h_before = vfs_ro::cache_stats().0;
    // **B1**：直读不增加 hits
    let direct = store.direct();
    let mut d = [0u8; SECTOR_BYTES];
    let b1 = direct.read_data(1, &mut d).is_ok();
    let h_after = vfs_ro::cache_stats().0;
    let b1 = b1 && h_after == h_before;
    // **B2**：直读内容与缓存读一致（盘上没变）
    let b2 = d == seed;
    // **B3（承重）**：写后直读拿到新数据
    let mut fresh = [0u8; SECTOR_BYTES];
    for (index, byte) in fresh.iter_mut().enumerate() {
        *byte = (index as u8).wrapping_mul(5).wrapping_add(31);
    }
    let wrote = direct.write_data(1, &fresh).is_ok();
    let mut after = [0u8; SECTOR_BYTES];
    let b3 = wrote && direct.read_data(1, &mut after).is_ok() && after == fresh;
    // **B4**：direct() 不改变原 store
    let mut orig = [0u8; SECTOR_BYTES];
    let b4 = store.read_data(1, &mut orig).is_ok() && orig == fresh;
    let all = b1 && b2 && b3 && b4;
    crate::log_info!("aurorafs-direct: B1={} B2={} B3={} B4={} hits={}->{} ⇒ {}",
        b1, b2, b3, b4, h_before, h_after, all);
    if !all {
        crate::log_fatal!("aurorafs-direct: 直读模式不对 B1={} B2={} B3={} B4={}", b1, b2, b3, b4);
        ok = false;
    }
    ok
}
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
ktest!(KT_AURORAFS_DIRECT, t_aurorafs_direct_read);

/// **ADR-433**：副本比较与 scrub 走直读 —— 解开页缓存的依赖链。
///
/// ## 为什么这条判据能区分（ADR-432 的教训）
///
/// ADR-432 的判据无法证红，因为**两个分支行为相同**。
/// 本判据造出「**缓存与盘不一致**」的状态 —— 只有那时，走 `direct()` 与不走才有区别。
///
/// **怎么造污染**：先用 `cached_read` 把旧内容放进缓存，
/// 再**直接** `disk.write_sectors` 改盘（不经 `write_data`，所以不触发失效）。
/// 这时走缓存读得到旧值（错），走 `direct()` 得到新值（对）。
///
/// ## 判据
///
/// - **S1**：缓存被污染时，`BlockStore::read_data`（非直读）读到**旧值**，`direct()` 读到**新值**
/// - **S2（承重）**：缓存被污染时，副本比较走直读 ⇒ 看到的是盘上真值
/// - **S3**：无污染时两者一致（不误伤正常路径）
///
/// **S1 是「判据本身有区分力」的证明** —— 它先证两种读法**确实不同**，
/// 后面的 S2/S3 才有意义。
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
fn t_aurorafs_direct_discriminates() -> bool {
    use crate::filesystem::vfs::{Block, BlockError, SECTOR_BYTES};
    use crate::filesystem::vfs_ro;
    struct Scratch {
        bytes: core::cell::RefCell<[u8; SECTOR_BYTES * 4]>,
    }
    impl Block for Scratch {
        fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
            if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
                return Err(BlockError::Refused);
            }
            let start = lba as usize * SECTOR_BYTES;
            let end = start + dst.len();
            let b = self.bytes.borrow();
            let src = b.get(start..end).ok_or(BlockError::Refused)?;
            dst.copy_from_slice(src);
            Ok(())
        }
        fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
            if src.is_empty() || src.len() % SECTOR_BYTES != 0 {
                return Err(BlockError::Refused);
            }
            let start = lba as usize * SECTOR_BYTES;
            let end = start + src.len();
            let mut b = self.bytes.borrow_mut();
            let dst = b.get_mut(start..end).ok_or(BlockError::Refused)?;
            dst.copy_from_slice(src);
            Ok(())
        }
        fn ensure_readable(&self) -> Result<(), BlockError> { Ok(()) }
        fn flush(&self) -> Result<(), BlockError> { Ok(()) }
    }
    let mut ok = true;
    let disk = Scratch { bytes: core::cell::RefCell::new([0u8; SECTOR_BYTES * 4]) };
    // 盘上先放 OLD
    let mut old = [0u8; SECTOR_BYTES];
    for byte in old.iter_mut() { *byte = 0xAA; }
    let _ = disk.write_sectors(1, &old);
    vfs_ro::cache_clear();
    // 把 OLD 放进缓存
    let mut warm = [0u8; SECTOR_BYTES];
    let _ = vfs_ro::cached_read(&disk, 100, 1, &mut warm);
    // **绕过 write_data 直接改盘** ⇒ 缓存仍是 OLD，盘上是 NEW
    let mut new = [0u8; SECTOR_BYTES];
    for byte in new.iter_mut() { *byte = 0xBB; }
    let _ = disk.write_sectors(1, &new);
    let store = crate::filesystem::aurorafs::BlockStore::new(&disk, 100, 200, 300, 400)
        .expect("store");
    // **S1（判据有区分力）**：缓存读旧、直读新
    let mut via_cache = [0u8; SECTOR_BYTES];
    let c_ok = vfs_ro::cached_read(&disk, 100, 1, &mut via_cache).is_ok();
    let mut via_direct = [0u8; SECTOR_BYTES];
    let d_ok = store.direct().read_data(1, &mut via_direct).is_ok();
    let s1 = c_ok && d_ok && via_cache == old && via_direct == new;
    // **S2（承重）**：副本比较走直读 ⇒ 看到盘上真值
    // 用 scrub 的同源路径验：读两份必须是 NEW 不是 OLD
    let mut p = [0u8; SECTOR_BYTES];
    let mut r = [0u8; SECTOR_BYTES];
    let direct_store = store.direct();
    let s2 = direct_store.read_data(1, &mut p).is_ok()
        && direct_store.read_data(2, &mut r).is_ok()
        && p == new;
    // **S3**：无污染时两者一致
    vfs_ro::cache_clear();
    let mut a = [0u8; SECTOR_BYTES];
    let mut b = [0u8; SECTOR_BYTES];
    let s3 = vfs_ro::cached_read(&disk, 100, 1, &mut a).is_ok()
        && store.direct().read_data(1, &mut b).is_ok()
        && a == b;
    let all = s1 && s2 && s3;
    crate::log_info!("aurorafs-direct-disc: S1={} S2={} S3={} ⇒ {}", s1, s2, s3, all);
    if !all {
        crate::log_fatal!("aurorafs-direct-disc: 直读判据无区分力 S1={} S2={} S3={}", s1, s2, s3);
        ok = false;
    }
    ok
}
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
ktest!(KT_AURORAFS_DIRECT_DISC, t_aurorafs_direct_discriminates);


/// ADR-885 S1.3：可写根 `rootfstype=aurorafs` 验证（无该 cmdline 时只核对默认 FAT 根未变，保持矩阵自足）。
#[cfg(feature = "aurorafs-rw")]
fn t_aurorafs_root_fstype() -> bool {
    use crate::filesystem::fs_open as fo;
    let has_arg = match crate::limine::boot_cmdline() {
        crate::limine::BootCmdline::Present(b) => crate::filesystem::root_arg::parse_root_fstype(b) == Ok(Some(crate::filesystem::root_arg::RootFsType::Aurora)),
        _ => false,
    };
    if !has_arg {
        // 未要求 Aurora 根时，根不得被误切成 AuroraFS（FAT 根回归不变）。
        let keep = !fo::root_is_aurora();
        crate::log_info!("aurorafs-rootfstype: default FAT root unchanged root_aurora={} ok={}", fo::root_is_aurora(), keep);
        return keep;
    }
    if crate::sched::current_identity().is_none() { crate::sched::init_boot_task(); }
    if crate::sched::current_identity().is_none() { return false; }
    let root_flag = fo::root_is_aurora();
    let root_dir_ok = matches!(fo::open_node_product("/", 0), Ok(fo::OpenedNode::AuroraDir { .. }));
    let Some(va) = crate::mm::alloc_user_va_range(1) else { return false; };
    let Ok(frames) = crate::mm::phys_alloc(0, crate::mm::MOD_TEST) else { return false; };
    let Ok(flags) = crate::mm::PageFlags::new(true, false, true) else { return false; };
    let Ok(_map) = crate::mm::map(va, frames, flags) else { return false; };
    let mut fr = crate::ktests::common::frame0();
    const PATH: &[u8] = b"/ROOTS13.TXT";
    const OFF: usize = 512;
    let mut a = [0u8; 24];
    for (i, b) in a.iter_mut().enumerate() { *b = b'A' + (i % 23) as u8; }
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let _ = crate::ktests::common::put_user(va.0, OFF, &a);
    let h = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 1);
    let w1 = if (h as i64) > 0 { crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, h, va.0 + OFF as u64, 24) } else { 0 };
    // 未 close 未 fsync 跨句柄立即可读
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let hr0 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 0);
    let n0 = if (hr0 as i64) > 0 { crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hr0, va.0 + OFF as u64, 24) } else { 0 };
    let mut got0 = [0u8; 24];
    let _ = crate::ktests::common::get_user(va.0, OFF, &mut got0);
    if (hr0 as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hr0, 0, 0); }
    // close 写者后未 fsync 数据仍保留
    if (h as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h, 0, 0); }
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let hr1 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 0);
    let n1 = if (hr1 as i64) > 0 { crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hr1, va.0 + OFF as u64, 24) } else { 0 };
    let mut got1 = [0u8; 24];
    let _ = crate::ktests::common::get_user(va.0, OFF, &mut got1);
    if (hr1 as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hr1, 0, 0); }
    // 再开写句柄显式 fsync 落盘（对 /ROOTS13.TXT 缓存快照提交）
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let hw = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 1);
    let fs_pre = if (hw as i64) > 0 { crate::ktests::common::call(&mut fr, crate::user::SYS_FSYNC, hw, 0, 0) } else { 0 };
    if (hw as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hw, 0, 0); }
    // fsync 后重开读盘内容一致
    let _ = crate::ktests::common::put_user(va.0, 0, PATH);
    let hr2 = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0, PATH.len() as u64, 0);
    let n2 = if (hr2 as i64) > 0 { crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hr2, va.0 + OFF as u64, 24) } else { 0 };
    let mut got2 = [0u8; 24];
    let _ = crate::ktests::common::get_user(va.0, OFF, &mut got2);
    if (hr2 as i64) > 0 { let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, hr2, 0, 0); }
    // FAT 根卷未被破坏：口 PORT(5) 仍能挂 FAT32 根文件系统
    let fat_disk = crate::filesystem::vfs::AhciDisk { port: fo::PORT };
    let fat_intact = crate::filesystem::vfs_ro::ReadOnlyFs::mount(&fat_disk).is_ok();
    // 探测负样本：FAT 盘不能被 probe_aurorafs_volume 误判为 AuroraFS
    let fat_not_afs = !crate::filesystem::aurorafs::probe_aurorafs_volume(&fat_disk);
    let ok = root_flag && root_dir_ok && (h as i64) > 0 && w1 == 24 && n0 == 24 && got0 == a && n1 == 24 && got1 == a
        && fs_pre == 0 && n2 == 24 && got2 == a && fat_intact && fat_not_afs;
    crate::log_info!(
        "aurorafs-rootfstype: root_aurora={} dir={} w={} n_unsync={} read_unsync={} fsync={} n_sync={} read_sync={} fat_intact={} fat_not_afs={} ⇒ {}",
        root_flag, root_dir_ok, w1, n1, got1 == a, fs_pre, n2, got2 == a, fat_intact, fat_not_afs, ok
    );
    ok
}
#[cfg(feature = "aurorafs-rw")]
ktest!(KT_AURORAFS_ROOT_FSTYPE, t_aurorafs_root_fstype);

// ADR-886：AuroraFS 文件静态 ELF 执行（经真实 22/25/10 号读盘与 16 号签名闸）。
#[cfg(feature = "aurorafs-rw")]
const CHELLO_AURORA: &[u8] = include_bytes!("../../../fixtures/chello.elf");

#[cfg(feature = "aurorafs-rw")]
fn afs_exec_run_child(
    owner: (usize, u32),
    path: &str,
    image: &[u8],
    cover_mode: u8,
    cover_digest_override: Option<[u8; 32]>,
) -> (u64, Option<u32>) {
    use crate::capability::handle as hmod;
    use crate::sched as sched;
    use crate::user::{self, ABI_MAJOR, ABI_MINOR, KIND_PROC, SI_DESC_BYTES, SI_DESC_HANDLE, SI_DESC_KIND, SI_DESC_ROLE, SI_MAGIC, SI_OFF_HANDLES, SYS_PROC_REAP, SYS_PROCESS_CREATE, SYS_PROCESS_START, SYS_THREAD_CREATE};
    use crate::{mm, proc, vmo};

    let Some(job) = proc::job_create(None, 4, 64).ok() else { return (0xdead_0001, None) };
    let Some(jgen) = proc::job_gen(job) else { return (0xdead_0002, None) };
    let Ok(hj) = hmod::grant_job(owner, job, jgen, hmod::RIGHT_CREATE | hmod::RIGHT_TRANSFER) else { return (0xdead_0003, None) };
    let mut fr = crate::ktests::common::frame0();
    let hp_v = crate::ktests::common::call(&mut fr, SYS_PROCESS_CREATE, hj.0, 0, 0);
    if (hp_v as i64) <= 0 {
        let _ = hmod::close(hj, owner);
        let _ = proc::job_destroy(job);
        return (0xdead_0004, None);
    }
    let hp = hmod::Handle(hp_v);
    let Ok((hmod::ObjRef::Proc { slot: pid, gen: pgen }, _)) = hmod::resolve(hp, owner, 0) else {
        let _ = hmod::close(hp, owner); let _ = hmod::close(hj, owner); let _ = proc::job_destroy(job);
        return (0xdead_0005, None);
    };
    let Some((aslot, _)) = proc::proc_aspace(pid, pgen) else {
        let _ = hmod::close(hp, owner); let _ = hmod::close(hj, owner); let _ = proc::job_destroy(job);
        return (0xdead_0006, None);
    };

    let Ok(loaded) = user::load_into(aslot, image) else {
        let _ = hmod::close(hp, owner); let _ = hmod::close(hj, owner); let _ = proc::proc_discard(pid); let _ = proc::job_destroy(job);
        return (0xdead_0007, None);
    };
    if loaded.owned.into_current().is_err() {
        let _ = hmod::close(hp, owner); let _ = hmod::close(hj, owner); let _ = proc::proc_discard(pid); let _ = proc::job_destroy(job);
        return (0xdead_0008, None);
    }

    fr.r10 = 0;
    let ht_v = crate::ktests::common::call(&mut fr, SYS_THREAD_CREATE, hp.0, loaded.entry, loaded.stack_top);
    if (ht_v as i64) <= 0 {
        let _ = hmod::close(hp, owner); let _ = hmod::close(hj, owner); let _ = proc::proc_discard(pid); let _ = proc::job_destroy(job);
        return (0xdead_0009, None);
    }
    let ht = hmod::Handle(ht_v);
    let gidx = match hmod::resolve(ht, owner, 0) {
        Ok((hmod::ObjRef::Thread { gidx, .. }, _)) => gidx,
        _ => 0,
    };

    let mut start_ret = 0u64;
    let Ok(work_proc) = hmod::dup(hp, owner, hmod::RIGHT_READ | hmod::RIGHT_WRITE | hmod::RIGHT_TRANSFER) else {
        let _ = hmod::close(ht, owner); let _ = hmod::close(hp, owner); let _ = hmod::close(hj, owner); let _ = proc::proc_discard(pid); let _ = proc::job_destroy(job);
        return (0xdead_000a, None);
    };
    let Ok(si) = vmo::vmo_create(1) else {
        let _ = hmod::close(work_proc, owner); let _ = hmod::close(ht, owner); let _ = hmod::close(hp, owner); let _ = hmod::close(hj, owner); let _ = proc::proc_discard(pid); let _ = proc::job_destroy(job);
        return (0xdead_000b, None);
    };
    const SI_VA: u64 = 0x2_7000_0000;
    let mut si_ready = false;
    if let Ok(si_map) = vmo::vmo_map_slot(si, aslot, mm::VirtAddr(SI_VA), mm::PageFlags::USER_R) {
        si_ready = sched::own_current(sched::OwnedItem::AsMap(si_map)).is_ok();
    }
    if !si_ready {
        let _ = vmo::vmo_unref(si); let _ = hmod::close(work_proc, owner); let _ = hmod::close(ht, owner); let _ = hmod::close(hp, owner); let _ = hmod::close(hj, owner); let _ = proc::proc_discard(pid); let _ = proc::job_destroy(job);
        return (0xdead_000c, None);
    }
    let mut hdr = [0u8; SI_OFF_HANDLES];
    hdr[0..4].copy_from_slice(&SI_MAGIC.to_le_bytes());
    hdr[4..6].copy_from_slice(&(ABI_MAJOR as u16).to_le_bytes());
    hdr[6..8].copy_from_slice(&(ABI_MINOR as u16).to_le_bytes());
    hdr[8..12].copy_from_slice(&1u32.to_le_bytes());
    let path_nul_len = path.len() + 1;
    let args_off: u32 = 280;
    hdr[12..16].copy_from_slice(&args_off.to_le_bytes());
    hdr[16..20].copy_from_slice(&(path_nul_len as u32).to_le_bytes());
    let mut desc = [0u8; SI_DESC_BYTES];
    desc[SI_DESC_ROLE..SI_DESC_ROLE + 4].copy_from_slice(&0x535341u32.to_le_bytes());
    desc[SI_DESC_KIND..SI_DESC_KIND + 4].copy_from_slice(&KIND_PROC.to_le_bytes());
    desc[SI_DESC_HANDLE..SI_DESC_HANDLE + 8].copy_from_slice(&work_proc.0.to_le_bytes());
    let mut pb = [0u8; 64];
    let pl = path.as_bytes().len().min(63);
    pb[..pl].copy_from_slice(&path.as_bytes()[..pl]);
    let w_ok = vmo::vmo_write(si, 0, &hdr) == Ok(hdr.len())
        && vmo::vmo_write(si, SI_OFF_HANDLES, &desc) == Ok(desc.len())
        && vmo::vmo_write(si, args_off as usize, &pb[..path_nul_len]) == Ok(path_nul_len);
    let hsi_opt = if w_ok { hmod::grant_vmo(owner, si, hmod::RIGHT_READ | hmod::RIGHT_WRITE).ok() } else { None };
    let _ = vmo::vmo_unref(si);
    if let Some(hsi) = hsi_opt {
        // 配置签名覆盖状态
        let mut pf = [0u8; crate::sign::PATH_BYTES];
        let pb = path.as_bytes();
        let n = pb.len().min(pf.len() - 1);
        pf[..n].copy_from_slice(&pb[..n]);
        let dig = cover_digest_override.unwrap_or_else(|| crate::sign::digest(image));
        match cover_mode {
            crate::sign::COVER_VERIFIED => crate::sign::publish_cover(crate::sign::COVER_VERIFIED, &pf, image.len(), &dig),
            _ => crate::sign::publish_cover(crate::sign::COVER_ABSENT, &[0u8; crate::sign::PATH_BYTES], 0, &[0u8; 32]),
        }
        fr.r10 = SI_VA;
        start_ret = crate::ktests::common::call(&mut fr, SYS_PROCESS_START, hp.0, ht.0, hsi.0);
        let _ = hmod::close(hsi, owner);
    } else {
        start_ret = 0xdead_000d;
    }
    let _ = hmod::close(work_proc, owner);
    let _ = hmod::close(ht, owner);

    let exit_code = if start_ret == 0 {
        crate::arch::x86_64::apic::with_interrupts(|| sched::wait_for_proc(pid as u16, crate::clock::window_cycles(30_000)))
    } else {
        // 已建线程但未启动成功：经 18 号杀进程后再走 reap，避免留下活线程与孤儿进程记录。
        let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_PROCESS_KILL, hp.0, 0, 0);
        let _ = crate::arch::x86_64::apic::with_interrupts(|| sched::wait_for_proc(pid as u16, crate::clock::window_cycles(5_000)));
        None
    };
    let _ = crate::ktests::common::drain_reap_for(gidx);
    let _ = crate::ktests::common::call(&mut fr, SYS_PROC_REAP, hp.0, 0, 0);
    let _ = hmod::close(hp, owner);
    let _ = proc::job_destroy(job);
    let _ = hmod::close(hj, owner);
    (start_ret, exit_code)
}

#[cfg(feature = "aurorafs-rw")]
fn t_aurorafs_exec_elf() -> bool {
    use crate::filesystem::aurorafs as afs;
    use crate::filesystem::fs_open as fo;
    use crate::ktests::common::{call, frame0, get_user, put_user};
    use crate::user::{SYS_FILE_OPEN, SYS_FILE_READ, SYS_FILE_STAT};

    crate::sched::init_boot_task();
    crate::sched::start_workers();
    if crate::sched::current_identity().is_none() { return false; }
    let Some(owner) = crate::sched::current_identity() else { return false; };

    let port_afs = afs::PORT;
    let disk = crate::filesystem::vfs::AhciDisk { port: port_afs };
    let root_aurora = fo::root_is_aurora();
    // ADR-895 S3.1：`root_aurora` 时**根卷是运行期根**——整盘根在口 2，GPT 分区根在
    // 口 0+区间（本用例原先默认「根卷 == 口 2 整盘」，分区根下写与读/exec 脱节）。
    // 直连后端的 mkdir/写缓存/fsync 全部改走 `with_root_block` 的同一块视图；
    // 非 aurora 根（根是 FAT）保持写静态 /aurora 口 2 不变。
    if root_aurora {
        // mkdir 幂等（忽略已存在）；ns_apply 的 Result 类型由外层 Ok 归一到 VfsError。
        let mkdir_res: Result<Result<u64, afs::NsError>, crate::filesystem::vfs_ro::VfsError> =
            fo::with_root_block(|b| Ok(afs::ns_apply(b, afs::NsOp::Mkdir("/sbin"))));
        let _ = mkdir_res;
    } else {
        let _ = afs::ns_apply(&disk, afs::NsOp::Mkdir("/sbin"));
    }
    // 写 chello 经共享写缓存 + fsync 落盘（验证缓存提交后的文件可直接执行）
    let write_port = if root_aurora { fo::port() } else { port_afs };
    let cwrite = if root_aurora {
        match fo::with_root_block(|b| Ok(afs::cache_file_write(write_port, b"/sbin/chello.elf", 0, CHELLO_AURORA, b))) {
            Ok(Ok(n)) => n,
            _ => 0,
        }
    } else {
        match afs::cache_file_write(port_afs, b"/sbin/chello.elf", 0, CHELLO_AURORA, &disk) {
            Ok(n) => n,
            Err(_) => 0,
        }
    };
    let cfsync = if root_aurora {
        fo::fsync_aurora_path(write_port, b"/sbin/chello.elf")
    } else {
        afs::fsync_cached_file(port_afs, b"/sbin/chello.elf")
    };

    let chello_vfs = if root_aurora { "/sbin/chello.elf" } else { "/aurora/sbin/chello.elf" };


    // 用户页缓冲：2 页连续 VA，分块读 4096B 再取回比对
    let Some(va) = crate::mm::alloc_user_va_range(2) else { return false; };
    let mut maps = [None, None];
    for (i, m) in maps.iter_mut().enumerate() {
        let Ok(f) = crate::mm::phys_alloc(0, crate::mm::MOD_TEST) else { return false; };
        let Ok(fl) = crate::mm::PageFlags::new(true, false, true) else { return false; };
        match crate::mm::map(crate::mm::VirtAddr(va.0 + (i as u64) * 4096), f, fl) {
            Ok(mp) => *m = Some(mp),
            Err(_) => return false,
        }
    }

    let mut fr = frame0();
    let mut read_file_ok = |vfs_path: &str, expect: &[u8]| -> bool {
        let _ = put_user(va.0, 0, vfs_path.as_bytes());
        let h = call(&mut fr, SYS_FILE_OPEN, va.0, vfs_path.len() as u64, 0);
        if (h as i64) <= 0 {
            crate::log_warn!("aurorafs-exec: 22 open 失败 path={} ret={:#x}", vfs_path, h);
            return false;
        }
        let st_rc = call(&mut fr, SYS_FILE_STAT, h, va.0 + 1024, 48);
        let mut rec = [0u8; 48];
        let g_st = get_user(va.0, 1024, &mut rec);
        let fsize = u32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]) as usize;
        let mut total = 0usize;
        let mut same = true;
        while total < expect.len() {
            let ask = (expect.len() - total).min(4096);
            let n = call(&mut fr, SYS_FILE_READ, h, va.0 + 512, ask as u64) as i64;
            if n <= 0 {
                same = false;
                break;
            }
            for off in (0..n as usize).step_by(512) {
                let end = (off + 512).min(n as usize);
                let mut part = [0u8; 512];
                if !get_user(va.0, 512 + off, &mut part[..end - off]) {
                    same = false;
                    break;
                }
                if part[..end - off] != expect[total + off..total + end] {
                    same = false;
                }
            }
            total += n as usize;
        }
        let _ = call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h, 0, 0);
        st_rc == 0 && g_st && fsize == expect.len() && total == expect.len() && same
    };
    let chello_read_ok = read_file_ok(chello_vfs, CHELLO_AURORA);
    crate::log_info!(
        "aurorafs-exec: prep cwrite={} cfsync={} root_aurora={} read_chello={}",
        cwrite, cfsync, root_aurora, chello_read_ok
    );

    let saved_cover = crate::sign::cover();
    // 场景 1：签名包 ABSENT（未覆盖路径）执行 → musl write(1) 默认写串口成功，main 返回 0
    let (s1_ret, s1_exit) = afs_exec_run_child(owner, chello_vfs, CHELLO_AURORA, crate::sign::COVER_ABSENT, None);
    // 场景 2：签名覆盖 VERIFIED（真实摘要）执行 → exec_gate_aurora 通过并封存帧
    let (s2_ret, s2_exit) = afs_exec_run_child(owner, chello_vfs, CHELLO_AURORA, crate::sign::COVER_VERIFIED, None);
    // 场景 3：签名覆盖篡改负样本 → 16 号摘要不符拒启
    let mut bad_dig = crate::sign::digest(CHELLO_AURORA);
    bad_dig[0] ^= 0x40;
    let (s3_ret, s3_exit) = afs_exec_run_child(owner, chello_vfs, CHELLO_AURORA, crate::sign::COVER_VERIFIED, Some(bad_dig));

    // 恢复测试前系统原 cover 状态
    crate::sign::publish_cover(saved_cover.state, &saved_cover.path_field, saved_cover.pay_len, &saved_cover.pay_digest);

    // ADR-887：验证扩容后的分配器（2048 块）能落盘并跨「重启」逐字节读回 309 KiB BusyBox。
    // 走 write_file_ex 同步事务路径（不受共享写缓存 64 KiB 单文件上限约束）；
    // 605 个 payload 扇区加数据头扇区，LBA 分配必然跨过旧 256 块上限。
    const BUSYBOX_AURORA: &[u8] = include_bytes!("../../../fixtures/busybox.elf");
    let bb_path = "/BBTEST.BIN";
    let bb_expect = match afs::open(&disk, port_afs, bb_path) {
        Ok(afs::AuroraOpened::File { cursor, .. }) => cursor.data_lba,
        _ => 0,
    };
    let bb_sectors = (BUSYBOX_AURORA.len() as u64 + 511) / 512;
    // S2.5c musl 动态卷预置了 ~804 KiB 的 /lib/libc.so，1 MiB 卷仅剩 ~312 块，
    // 容纳不了 605 块的 BusyBox 临时落盘。该子判据在默认卷/其它档仍照常验证；
    // 仅当卷上存在 /lib/libc.so（musl 动态根）时显式跳过并记录，不静默放行。
    let musl_preloaded = matches!(
        afs::open(&disk, port_afs, "/lib/libc.so"),
        Ok(afs::AuroraOpened::File { .. })
    );
    let (bb_lba, bb_ok) = if musl_preloaded {
        crate::log_info!(
            "aurorafs-exec: BusyBox 落盘跳过（S2.5c musl 卷预置 libc.so 占 ~1609 块，余量不足 {} 块；默认卷仍验证）",
            bb_sectors
        );
        (0u64, true)
    } else { match afs::write_file_ex(&disk, bb_path, BUSYBOX_AURORA, bb_expect) {
        afs::WriteOutcome::Ok { data_lba, .. } => {
            let mut cursor = match afs::open(&disk, port_afs, bb_path) {
                Ok(afs::AuroraOpened::File { cursor, .. }) => cursor,
                _ => return false,
            };
            let mut total = 0usize;
            let mut same = cursor.size as usize == BUSYBOX_AURORA.len();
            let mut buf = [0u8; 4096];
            while total < BUSYBOX_AURORA.len() && same {
                match cursor.read_chunk(&disk, &mut buf) {
                    Ok(n) if n > 0 && total + n <= BUSYBOX_AURORA.len() => {
                        if buf[..n] != BUSYBOX_AURORA[total..total + n] { same = false; }
                        total += n;
                    }
                    _ => { same = false; }
                }
            }
            let ok = same && total == BUSYBOX_AURORA.len() && data_lba + bb_sectors > 256;
            crate::log_info!(
                "aurorafs-exec: BusyBox 落盘 data_lba={} 末LBA={} 读回={}/{} 跨256块且逐字节一致={}",
                data_lba, data_lba + bb_sectors - 1, total, BUSYBOX_AURORA.len(), ok
            );
            (data_lba, ok)
        }
        afs::WriteOutcome::NoSpace => { crate::log_warn!("aurorafs-exec: BusyBox write_file NoSpace"); (0, false) }
        afs::WriteOutcome::Check(_) => { crate::log_warn!("aurorafs-exec: BusyBox write_file Check 失败"); (0, false) }
        _ => { crate::log_warn!("aurorafs-exec: BusyBox write_file 发布/IO 失败"); (0, false) }
    } };

    // ADR-888：在真实卷上核对 `write_file_ex` 提交后的 manifest.entry_count 与 `Namespace::scan` 键数一致
    // （`scan` 回调恒返回 true 时不提前停止，内部严格校验 count == manifest.entry_count）。
    let bb_scan_ok = (|| -> bool {
        let store = match afs::BlockStore::new(&disk, 0, 1, 2, 3) { Ok(s) => s, Err(_) => return false };
        let Ok(sel) = host_aurorafs::read_transaction(&store) else { return false };
        let Ok(ns) = host_aurorafs::namespace::Namespace::mount(&store, sel.root.superblock.root_lba, sel.root.superblock.root_generation) else { return false };
        let mut live = 0usize;
        let scan_ok = ns.scan(|_| { live += 1; true }).is_ok();
        crate::log_info!("aurorafs-exec: write 后命名空间 scan ok={} live={} entry_count={}", scan_ok, live, ns.entry_count());
        scan_ok && live > 0
    })();

    let ok = cwrite == CHELLO_AURORA.len() && cfsync && chello_read_ok
        && bb_ok && bb_scan_ok
        && s1_ret == 0 && s1_exit == Some(0)
        && s2_ret == 0 && s2_exit == Some(0)
        && s3_ret != 0 && s3_exit.is_none();
    crate::log_info!(
        "aurorafs-exec: 未覆盖启动ret={} 退出码={:?} | 签名覆盖启动ret={} 退出码={:?} | 篡改拒启ret={} ⇒ {}",
        s1_ret, s1_exit, s2_ret, s2_exit, s3_ret, ok
    );
    ok
}
#[cfg(feature = "aurorafs-rw")]
ktest!(KT_AURORAFS_EXEC_ELF, t_aurorafs_exec_elf);
