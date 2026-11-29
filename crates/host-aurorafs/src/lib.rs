#![no_std]

pub mod alloc;
pub mod update;

pub const MAGIC: &[u8; 8] = b"AURORAFS";
pub const VERSION: u16 = 1;
pub const SLOT_BYTES: usize = 512;
pub const CHECKSUM_OFFSET: usize = 508;

const FLAGS_OFFSET: usize = 12;
const GENERATION_OFFSET: usize = 16;
const ROOT_LBA_OFFSET: usize = 24;
const ROOT_GENERATION_OFFSET: usize = 32;
const SNAPSHOT_OFFSET: usize = 40;
const PARENT_OFFSET: usize = 48;
const RESERVED_OFFSET: usize = 56;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Superblock {
    pub feature_flags: u32,
    pub generation: u64,
    pub root_lba: u64,
    pub root_generation: u64,
    pub snapshot_id: u64,
    pub snapshot_parent: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatError {
    Length,
    Magic,
    Version,
    HeaderBytes,
    Reserved,
    Checksum,
    NoValidSlot,
    GenerationConflict,
    GenerationNotNewer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    A,
    B,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionReason {
    Latest,
    Fallback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub slot: Slot,
    pub superblock: Superblock,
    pub reason: SelectionReason,
}

fn put_u16(bytes: &mut [u8; SLOT_BYTES], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8; SLOT_BYTES], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8; SLOT_BYTES], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3],
        bytes[offset + 4], bytes[offset + 5], bytes[offset + 6], bytes[offset + 7],
    ])
}

fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x82f6_3b78 } else { crc >> 1 };
        }
    }
    !crc
}

pub fn encode_slot(superblock: &Superblock, out: &mut [u8; SLOT_BYTES]) -> Result<(), FormatError> {
    out.fill(0);
    out[..8].copy_from_slice(MAGIC);
    put_u16(out, 8, VERSION);
    put_u16(out, 10, SLOT_BYTES as u16);
    put_u32(out, FLAGS_OFFSET, superblock.feature_flags);
    put_u64(out, GENERATION_OFFSET, superblock.generation);
    put_u64(out, ROOT_LBA_OFFSET, superblock.root_lba);
    put_u64(out, ROOT_GENERATION_OFFSET, superblock.root_generation);
    put_u64(out, SNAPSHOT_OFFSET, superblock.snapshot_id);
    put_u64(out, PARENT_OFFSET, superblock.snapshot_parent);
    let checksum = crc32c(&out[..CHECKSUM_OFFSET]);
    out[CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
    Ok(())
}

pub fn decode_slot(bytes: &[u8]) -> Result<Superblock, FormatError> {
    if bytes.len() != SLOT_BYTES {
        return Err(FormatError::Length);
    }
    if &bytes[..8] != MAGIC {
        return Err(FormatError::Magic);
    }
    if read_u16(bytes, 8) != VERSION {
        return Err(FormatError::Version);
    }
    if read_u16(bytes, 10) != SLOT_BYTES as u16 {
        return Err(FormatError::HeaderBytes);
    }
    if bytes[RESERVED_OFFSET..CHECKSUM_OFFSET].iter().any(|&byte| byte != 0) {
        return Err(FormatError::Reserved);
    }
    let expected = read_u32(bytes, CHECKSUM_OFFSET);
    if crc32c(&bytes[..CHECKSUM_OFFSET]) != expected {
        return Err(FormatError::Checksum);
    }
    Ok(Superblock {
        feature_flags: read_u32(bytes, FLAGS_OFFSET),
        generation: read_u64(bytes, GENERATION_OFFSET),
        root_lba: read_u64(bytes, ROOT_LBA_OFFSET),
        root_generation: read_u64(bytes, ROOT_GENERATION_OFFSET),
        snapshot_id: read_u64(bytes, SNAPSHOT_OFFSET),
        snapshot_parent: read_u64(bytes, PARENT_OFFSET),
    })
}

pub fn select_latest(a: &[u8], b: &[u8]) -> Result<Selection, FormatError> {
    let left = decode_slot(a);
    let right = decode_slot(b);
    match (left, right) {
        (Ok(left), Ok(right)) => {
            if left.generation > right.generation {
                Ok(Selection { slot: Slot::A, superblock: left, reason: SelectionReason::Latest })
            } else if right.generation > left.generation {
                Ok(Selection { slot: Slot::B, superblock: right, reason: SelectionReason::Latest })
            } else if left == right {
                Ok(Selection { slot: Slot::A, superblock: left, reason: SelectionReason::Latest })
            } else {
                Err(FormatError::GenerationConflict)
            }
        }
        (Ok(left), Err(_)) => Ok(Selection { slot: Slot::A, superblock: left, reason: SelectionReason::Fallback }),
        (Err(_), Ok(right)) => Ok(Selection { slot: Slot::B, superblock: right, reason: SelectionReason::Fallback }),
        (Err(_), Err(_)) => Err(FormatError::NoValidSlot),
    }
}

pub trait Store {
    type Error;
    fn read_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], Self::Error>;
    fn write_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Self::Error>;
    fn flush(&self) -> Result<(), Self::Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreError<E> {
    Format(FormatError),
    Io(E),
}

pub fn read_latest<S: Store>(store: &S) -> Result<Selection, StoreError<S::Error>> {
    let a = store.read_slot(Slot::A).map_err(StoreError::Io)?;
    let b = store.read_slot(Slot::B).map_err(StoreError::Io)?;
    select_latest(&a, &b).map_err(StoreError::Format)
}

/// 数据已由调用方 flush 后，把新 root 写入非活动槽并 flush 该槽。
pub fn publish_root<S: Store>(
    store: &S,
    current: &Selection,
    next: &Superblock,
) -> Result<Selection, StoreError<S::Error>> {
    if next.generation <= current.superblock.generation {
        return Err(StoreError::Format(FormatError::GenerationNotNewer));
    }
    let target = match current.slot {
        Slot::A => Slot::B,
        Slot::B => Slot::A,
    };
    let mut bytes = [0u8; SLOT_BYTES];
    encode_slot(next, &mut bytes).map_err(StoreError::Format)?;
    store.write_slot(target, &bytes).map_err(StoreError::Io)?;
    store.flush().map_err(StoreError::Io)?;
    Ok(Selection { slot: target, superblock: *next, reason: SelectionReason::Latest })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::{Cell, RefCell};

    fn sample() -> Superblock {
        Superblock {
            feature_flags: 0x5a5a,
            generation: 7,
            root_lba: 0x1234_5678,
            root_generation: 7,
            snapshot_id: 0x8877_6655,
            snapshot_parent: 0x1122_3344,
        }
    }

    fn encoded(value: &Superblock) -> [u8; SLOT_BYTES] {
        let mut out = [0u8; SLOT_BYTES];
        assert_eq!(encode_slot(value, &mut out), Ok(()));
        out
    }

    #[test]
    fn crc32c_known_answer_and_roundtrip() {
        assert_eq!(crc32c(b"123456789"), 0xe306_9283);
        let value = sample();
        let bytes = encoded(&value);
        assert_eq!(decode_slot(&bytes), Ok(value));
    }

    #[test]
    fn every_single_bit_flip_is_rejected() {
        let bytes = encoded(&sample());
        for index in 0..SLOT_BYTES {
            for bit in 0..8 {
                let mut changed = bytes;
                changed[index] ^= 1 << bit;
                assert!(decode_slot(&changed).is_err(), "accepted flip at {index}:{bit}");
            }
        }
    }

    #[test]
    fn torn_newer_slot_falls_back() {
        let older = encoded(&sample());
        let mut newer = encoded(&Superblock { generation: 8, ..sample() });
        newer[300] ^= 0x80;
        let selected = match select_latest(&older, &newer) {
            Ok(value) => value,
            Err(error) => panic!("older slot must remain usable: {error:?}"),
        };
        assert_eq!(selected.slot, Slot::A);
        assert_eq!(selected.superblock.generation, 7);
        assert_eq!(selected.reason, SelectionReason::Fallback);
    }

    #[test]
    fn equal_generation_different_content_conflicts() {
        let left = encoded(&sample());
        let right = encoded(&Superblock { root_lba: 99, ..sample() });
        assert_eq!(select_latest(&left, &right), Err(FormatError::GenerationConflict));
    }

    #[test]
    fn two_bad_slots_are_rejected() {
        assert_eq!(select_latest(&[0u8; SLOT_BYTES], &[0xff; SLOT_BYTES]), Err(FormatError::NoValidSlot));
    }

    #[test]
    fn reserved_bytes_are_covered_by_validation() {
        let mut bytes = encoded(&sample());
        bytes[RESERVED_OFFSET] = 1;
        let checksum = crc32c(&bytes[..CHECKSUM_OFFSET]);
        bytes[CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(decode_slot(&bytes), Err(FormatError::Reserved));
    }

    fn must<T, E: core::fmt::Debug>(result: Result<T, E>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("unexpected error: {error:?}"),
        }
    }

    struct MemStore {
        slots: RefCell<[u8; SLOT_BYTES * 2]>,
        flushes: Cell<usize>,
        writes: Cell<usize>,
        flush_write_count: Cell<usize>,
        fail_write: Cell<bool>,
        fail_flush: Cell<bool>,
    }

    impl MemStore {
        fn new() -> Self {
            Self {
                slots: RefCell::new([0u8; SLOT_BYTES * 2]),
                flushes: Cell::new(0),
                writes: Cell::new(0),
                flush_write_count: Cell::new(0),
                fail_write: Cell::new(false),
                fail_flush: Cell::new(false),
            }
        }

        fn range(&self, slot: Slot) -> core::ops::Range<usize> {
            match slot {
                Slot::A => 0..SLOT_BYTES,
                Slot::B => SLOT_BYTES..SLOT_BYTES * 2,
            }
        }
    }

    impl Store for MemStore {
        type Error = &'static str;

        fn read_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], Self::Error> {
            let range = self.range(slot);
            let mut out = [0u8; SLOT_BYTES];
            out.copy_from_slice(&self.slots.borrow()[range]);
            Ok(out)
        }

        fn write_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Self::Error> {
            if self.fail_write.get() {
                return Err("write failed");
            }
            let range = self.range(slot);
            self.slots.borrow_mut()[range].copy_from_slice(bytes);
            self.writes.set(self.writes.get() + 1);
            Ok(())
        }

        fn flush(&self) -> Result<(), Self::Error> {
            self.flushes.set(self.flushes.get() + 1);
            self.flush_write_count.set(self.writes.get());
            if self.fail_flush.get() { Err("flush failed") } else { Ok(()) }
        }
    }

    #[test]
    fn publish_root_uses_inactive_slot_and_flushes() {
        let store = MemStore::new();
        let older = encoded(&sample());
        must(store.write_slot(Slot::A, &older));
        let current = must(read_latest(&store));
        let next = Superblock { generation: 8, root_lba: 0x9999, ..sample() };
        let published = must(publish_root(&store, &current, &next));
        assert_eq!(published.slot, Slot::B);
        assert_eq!(published.superblock, next);
        assert_eq!(store.flushes.get(), 1);
        assert_eq!(store.flush_write_count.get(), 2);
        assert_eq!(must(store.read_slot(Slot::A)), older);
        assert_eq!(must(read_latest(&store)).slot, Slot::B);
    }

    #[test]
    fn publish_root_rejects_nonincreasing_generation() {
        let store = MemStore::new();
        let current = Selection { slot: Slot::A, superblock: sample(), reason: SelectionReason::Latest };
        assert_eq!(publish_root(&store, &current, &sample()), Err(StoreError::Format(FormatError::GenerationNotNewer)));
        assert_eq!(store.flushes.get(), 0);
    }

    #[test]
    fn write_failure_does_not_flush_or_change_selection() {
        let store = MemStore::new();
        let older = encoded(&sample());
        must(store.write_slot(Slot::A, &older));
        let current = must(read_latest(&store));
        store.fail_write.set(true);
        let next = Superblock { generation: 8, ..sample() };
        assert_eq!(publish_root(&store, &current, &next), Err(StoreError::Io("write failed")));
        assert_eq!(store.flushes.get(), 0);
        assert_eq!(must(read_latest(&store)).slot, Slot::A);
    }

    #[test]
    fn flush_failure_is_reported_without_claiming_commit() {
        let store = MemStore::new();
        let older = encoded(&sample());
        must(store.write_slot(Slot::A, &older));
        let current = must(read_latest(&store));
        store.fail_flush.set(true);
        let next = Superblock { generation: 8, ..sample() };
        assert_eq!(publish_root(&store, &current, &next), Err(StoreError::Io("flush failed")));
        assert_eq!(store.flushes.get(), 1);
    }
}
