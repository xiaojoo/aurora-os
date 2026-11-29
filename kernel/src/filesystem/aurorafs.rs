//! ADR-280：AuroraFS 双 superblock 的块设备适配器。

use host_aurorafs::alloc::AllocatorRecord;
use host_aurorafs::{self, BlockData, DataStore, RecordStore, Selection, Slot, Store, StoreError, Superblock, TransactionSelection};
use super::vfs::{Block, BlockError, SECTOR_BYTES};

pub struct BlockStore<'a> {
    disk: &'a dyn Block,
    slot_a: u64,
    slot_b: u64,
    record_a: u64,
    record_b: u64,
}

impl<'a> BlockStore<'a> {
    pub const fn new(
        disk: &'a dyn Block,
        slot_a: u64,
        slot_b: u64,
        record_a: u64,
        record_b: u64,
    ) -> Result<Self, BlockError> {
        if slot_a == slot_b || record_a == record_b
            || slot_a == record_a || slot_a == record_b
            || slot_b == record_a || slot_b == record_b
        {
            return Err(BlockError::Refused);
        }
        Ok(Self { disk, slot_a, slot_b, record_a, record_b })
    }

    fn lba(&self, slot: Slot) -> u64 {
        match slot {
            Slot::A => self.slot_a,
            Slot::B => self.slot_b,
        }
    }

    fn record_lba(&self, slot: Slot) -> u64 {
        match slot {
            Slot::A => self.record_a,
            Slot::B => self.record_b,
        }
    }
}

impl Store for BlockStore<'_> {
    fn read_slot(&self, slot: Slot) -> Result<[u8; host_aurorafs::SLOT_BYTES], Self::Error> {
        let mut bytes = [0u8; host_aurorafs::SLOT_BYTES];
        self.disk.read_sectors(self.lba(slot), &mut bytes)?;
        Ok(bytes)
    }

    fn write_slot(&self, slot: Slot, bytes: &[u8; host_aurorafs::SLOT_BYTES]) -> Result<(), Self::Error> {
        self.disk.write_sectors(self.lba(slot), bytes)
    }

    fn flush(&self) -> Result<(), Self::Error> {
        #[cfg(feature = "fault-aurorafs-store-skip-flush")]
        {
            let _ = self;
            Ok(())
        }
        #[cfg(not(feature = "fault-aurorafs-store-skip-flush"))]
        {
            self.disk.flush()
        }
    }
}

impl RecordStore for BlockStore<'_> {
    fn read_record_slot(&self, slot: Slot) -> Result<[u8; host_aurorafs::SLOT_BYTES], Self::Error> {
        let mut bytes = [0u8; host_aurorafs::SLOT_BYTES];
        self.disk.read_sectors(self.record_lba(slot), &mut bytes)?;
        Ok(bytes)
    }

    fn write_record_slot(&self, slot: Slot, bytes: &[u8; host_aurorafs::SLOT_BYTES]) -> Result<(), Self::Error> {
        self.disk.write_sectors(self.record_lba(slot), bytes)
    }
}

impl BlockData for BlockStore<'_> {
    type Error = BlockError;

    fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.check_data_range(lba, bytes.len())?;
        self.disk.read_sectors(lba, bytes)
    }

    fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Self::Error> {
        self.check_data_range(lba, bytes.len())?;
        self.disk.write_sectors(lba, bytes)
    }
}

impl DataStore for BlockStore<'_> {}

impl BlockStore<'_> {
    fn check_data_range(&self, lba: u64, len: usize) -> Result<(), BlockError> {
        if len == 0 || len % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        let sectors = (len / SECTOR_BYTES) as u64;
        let end = lba.checked_add(sectors).ok_or(BlockError::Refused)?;
        for metadata in [self.slot_a, self.slot_b, self.record_a, self.record_b] {
            if lba <= metadata && metadata < end {
                return Err(BlockError::Refused);
            }
        }
        Ok(())
    }
}

pub fn read_latest(store: &BlockStore<'_>) -> Result<Selection, StoreError<BlockError>> {
    host_aurorafs::read_latest(store)
}

pub fn publish_root(
    store: &BlockStore<'_>,
    current: &Selection,
    next: &Superblock,
) -> Result<Selection, StoreError<BlockError>> {
    host_aurorafs::publish_root(store, current, next)
}

pub fn read_transaction(store: &BlockStore<'_>) -> Result<TransactionSelection, StoreError<BlockError>> {
    host_aurorafs::read_transaction(store)
}

pub fn publish_transaction(
    store: &BlockStore<'_>,
    current: &TransactionSelection,
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<TransactionSelection, StoreError<BlockError>> {
    host_aurorafs::publish_transaction(store, current, next, record)
}

pub fn publish_data_transaction(
    store: &BlockStore<'_>,
    current: &TransactionSelection,
    data_lba: u64,
    data: &[u8; host_aurorafs::SLOT_BYTES],
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<TransactionSelection, StoreError<BlockError>> {
    host_aurorafs::publish_data_transaction(store, current, data_lba, data, next, record)
}

pub fn stage_data_object(
    store: &BlockStore<'_>,
    current: &TransactionSelection,
    data_lba: u64,
    payload_bytes: u32,
    payload: &[u8],
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<host_aurorafs::writeback::StagedObject, StoreError<BlockError>> {
    host_aurorafs::stage_data_object(store, current, data_lba, payload_bytes, payload, next, record)
}

pub fn publish_data_object_transaction(
    store: &BlockStore<'_>,
    current: &TransactionSelection,
    data_lba: u64,
    payload_bytes: u32,
    payload: &[u8],
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<TransactionSelection, StoreError<BlockError>> {
    host_aurorafs::publish_data_object_transaction(
        store, current, data_lba, payload_bytes, payload, next, record,
    )
}

pub fn read_data_object(
    store: &BlockStore<'_>,
    root_lba: u64,
    generation: u64,
    payload: &mut [u8],
) -> Result<host_aurorafs::data::DataHeader, StoreError<BlockError>> {
    host_aurorafs::read_data_object(store, root_lba, generation, payload)
}

pub fn publish_replicated_data_object_transaction(
    store: &BlockStore<'_>,
    current: &TransactionSelection,
    primary_lba: u64,
    replica_lba: u64,
    payload_bytes: u32,
    payload: &[u8],
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<TransactionSelection, StoreError<BlockError>> {
    host_aurorafs::publish_replicated_data_object_transaction(
        store, current, primary_lba, replica_lba, payload_bytes, payload, next, record,
    )
}

pub fn read_replicated_data_object(
    store: &BlockStore<'_>,
    root_lba: u64,
    generation: u64,
    primary_payload: &mut [u8],
    replica_payload: &mut [u8],
) -> Result<(host_aurorafs::data::DataHeader, host_aurorafs::data::DataHeader), StoreError<BlockError>> {
    host_aurorafs::read_replicated_data_object(
        store, root_lba, generation, primary_payload, replica_payload,
    )
}

pub fn scrub_replicated_data_object(
    store: &BlockStore<'_>,
    root_lba: u64,
    generation: u64,
    primary_payload: &mut [u8],
    replica_payload: &mut [u8],
) -> Result<host_aurorafs::ScrubResult, StoreError<BlockError>> {
    host_aurorafs::scrub_replicated_data_object(
        store, root_lba, generation, primary_payload, replica_payload,
    )
}

const _: () = assert!(host_aurorafs::SLOT_BYTES == SECTOR_BYTES);
const _: () = assert!(host_aurorafs::alloc::RECORD_BYTES <= SECTOR_BYTES);
