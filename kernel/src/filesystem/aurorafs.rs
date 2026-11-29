//! ADR-280：AuroraFS 双 superblock 的块设备适配器。

use host_aurorafs::{self, Selection, Slot, Store, StoreError, Superblock};
use super::vfs::{Block, BlockError, SECTOR_BYTES};

pub struct BlockStore<'a> {
    disk: &'a dyn Block,
    slot_a: u64,
    slot_b: u64,
}

impl<'a> BlockStore<'a> {
    pub const fn new(disk: &'a dyn Block, slot_a: u64, slot_b: u64) -> Self {
        Self { disk, slot_a, slot_b }
    }

    fn lba(&self, slot: Slot) -> u64 {
        match slot {
            Slot::A => self.slot_a,
            Slot::B => self.slot_b,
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

const _: () = assert!(host_aurorafs::SLOT_BYTES == SECTOR_BYTES);
