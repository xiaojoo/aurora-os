//! ADR-280：AuroraFS 双 superblock 的块设备适配器。

use host_aurorafs::alloc::AllocatorRecord;
use host_aurorafs::{self, DataStore, RecordStore, Selection, Slot, Store, StoreError, Superblock, TransactionSelection};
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
    type Error = BlockError;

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

impl DataStore for BlockStore<'_> {
    fn write_data(&self, lba: u64, bytes: &[u8; host_aurorafs::SLOT_BYTES]) -> Result<(), Self::Error> {
        if lba == self.slot_a || lba == self.slot_b || lba == self.record_a || lba == self.record_b {
            return Err(BlockError::Refused);
        }
        self.disk.write_sectors(lba, bytes)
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

const _: () = assert!(host_aurorafs::SLOT_BYTES == SECTOR_BYTES);
const _: () = assert!(host_aurorafs::alloc::RECORD_BYTES <= SECTOR_BYTES);
