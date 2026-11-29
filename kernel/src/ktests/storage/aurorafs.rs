use core::cell::{Cell, RefCell};

use crate::filesystem::aurorafs::{self, BlockStore};
use crate::filesystem::vfs::{Block, BlockError, DiskKey, SECTOR_BYTES};
use crate::ktest;
use host_aurorafs::alloc::{self, AllocatorRecord, CowAllocator};
use host_aurorafs::data::DataError;
use host_aurorafs::{encode_slot, BlockData, SelectionReason, Slot, StoreError, Superblock};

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
    let record = AllocatorRecord { slot: Slot::A, generation: 7, used: 1, bitmap: [1, 0, 0, 0] };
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
    let ok = published_ok && flush_after_publish == 1 && selected_ok && failure_ok
        && transaction_ok && data_ok && object_ok && writeback_ok && replica_ok && scrub_ok && snapshot_ok && btree_ok;
    crate::log_info!(
        "aurorafs-store: 发布={} flush={} 选择={} 失败不伪提交={} 事务={} 数据={} 对象={} 写回={} 副本={} scrub={} 快照={} B树={} ⇒ {}",
        published_ok, flush_after_publish, selected_ok, failure_ok, transaction_ok, data_ok, object_ok, writeback_ok, replica_ok, scrub_ok, snapshot_ok, btree_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-store: 判据不成立");
    }
    ok
}

ktest!(KT_AURORAFS_STORE, t_aurorafs_store);
