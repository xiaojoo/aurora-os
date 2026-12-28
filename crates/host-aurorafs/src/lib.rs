//! AuroraFS 纯逻辑层：分配器记录、B 树、命名空间、快照与更新链/事务验证。
//!
//! //! 本 crate 是内核与宿主工具共享的内部 `no_std` 实现，不是对外发布的 SDK 库；
//! 公开项按实现直接暴露给同仓库调用者，因此在这里关闭 `missing_docs`（其余 lint 不变）。
#![no_std]
#![allow(missing_docs)]

pub mod alloc;
pub mod btree;
pub mod data;
pub mod namespace;
pub mod snapshot;
pub mod lamport;
pub mod sha256;
pub mod tuf;
pub mod update;
pub mod writeback;
pub mod write;

use alloc::{AllocatorRecord, RecordError};
use data::DataError;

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
    AllocatorRecord(RecordError),
    AllocatorMismatch,
    AllocatorGeneration,
    AllocatorSlot,
    DataRootMismatch,
    DataObject(DataError),
    WritebackInvariant,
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

pub(crate) fn crc32c(bytes: &[u8]) -> u32 {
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

pub trait BlockData {
    type Error;
    fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Self::Error>;
    fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Self::Error>;
}

pub trait Store: BlockData {
    fn read_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], Self::Error>;
    fn write_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Self::Error>;
    fn flush(&self) -> Result<(), Self::Error>;
}

pub trait RecordStore: Store {
    fn read_record_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], Self::Error>;
    fn write_record_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Self::Error>;
}

pub trait DataStore: RecordStore {}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransactionSelection {
    pub root: Selection,
    pub allocator_slot: Slot,
    pub allocator: AllocatorRecord,
}

fn record_consistent(record: &AllocatorRecord) -> bool {
    record.bitmap.iter().map(|word| word.count_ones()).sum::<u32>() == record.used
}

pub fn read_transaction<S: RecordStore>(
    store: &S,
) -> Result<TransactionSelection, StoreError<S::Error>> {
    let root_a = decode_slot(&store.read_slot(Slot::A).map_err(StoreError::Io)?);
    let root_b = decode_slot(&store.read_slot(Slot::B).map_err(StoreError::Io)?);
    let record_a = alloc::decode_record_sector(
        &store.read_record_slot(Slot::A).map_err(StoreError::Io)?,
    ).map_err(FormatError::AllocatorRecord);
    let record_b = alloc::decode_record_sector(
        &store.read_record_slot(Slot::B).map_err(StoreError::Io)?,
    ).map_err(FormatError::AllocatorRecord);
    let pair_a = match (&root_a, &record_a) {
        (Ok(root), Ok(record)) if record_consistent(record) && record.slot == Slot::A
            && root.root_generation == record.generation =>
        {
            Some((*root, *record))
        }
        _ => None,
    };
    let pair_b = match (&root_b, &record_b) {
        (Ok(root), Ok(record)) if record_consistent(record) && record.slot == Slot::B
            && root.root_generation == record.generation =>
        {
            Some((*root, *record))
        }
        _ => None,
    };
    let selected = match (pair_a, pair_b) {
        (Some((left_root, left_record)), Some((right_root, right_record))) => {
            if left_root.generation == right_root.generation {
                if left_root != right_root || left_record != right_record {
                    return Err(StoreError::Format(FormatError::GenerationConflict));
                }
                Some((Slot::A, left_root, left_record, SelectionReason::Latest))
            } else if left_root.generation > right_root.generation {
                Some((Slot::A, left_root, left_record, SelectionReason::Latest))
            } else {
                Some((Slot::B, right_root, right_record, SelectionReason::Latest))
            }
        }
        (Some(pair), None) => Some((Slot::A, pair.0, pair.1, SelectionReason::Fallback)),
        (None, Some(pair)) => Some((Slot::B, pair.0, pair.1, SelectionReason::Fallback)),
        (None, None) => {
            if root_a.is_ok() || root_b.is_ok() || record_a.is_ok() || record_b.is_ok() {
                return Err(StoreError::Format(FormatError::AllocatorMismatch));
            }
            return Err(StoreError::Format(FormatError::NoValidSlot));
        }
    };
    let (slot, superblock, allocator, reason) = match selected {
        Some(value) => value,
        None => return Err(StoreError::Format(FormatError::NoValidSlot)),
    };
    Ok(TransactionSelection {
        root: Selection { slot, superblock, reason },
        allocator_slot: slot,
        allocator,
    })
}

fn transaction_target(
    current: &TransactionSelection,
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<Slot, FormatError> {
    if current.root.slot != current.allocator_slot
        || current.allocator.slot != current.allocator_slot
        || current.root.superblock.root_generation != current.allocator.generation
    {
        return Err(FormatError::AllocatorMismatch);
    }
    if next.generation <= current.root.superblock.generation {
        return Err(FormatError::GenerationNotNewer);
    }
    if record.generation <= current.allocator.generation {
        return Err(FormatError::AllocatorGeneration);
    }
    let target = match current.root.slot {
        Slot::A => Slot::B,
        Slot::B => Slot::A,
    };
    if record.slot != target {
        return Err(FormatError::AllocatorSlot);
    }
    if !record_consistent(record) {
        return Err(FormatError::AllocatorMismatch);
    }
    if next.root_generation != record.generation {
        return Err(FormatError::AllocatorMismatch);
    }
    Ok(target)
}

/// 数据已由调用方写入并 flush；本函数只提交分配器 metadata 与 root。
pub fn publish_transaction<S: RecordStore>(
    store: &S,
    current: &TransactionSelection,
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<TransactionSelection, StoreError<S::Error>> {
    let target = transaction_target(current, next, record).map_err(StoreError::Format)?;
    let mut bytes = [0u8; SLOT_BYTES];
    alloc::encode_record_sector(record, &mut bytes)
        .map_err(|error| StoreError::Format(FormatError::AllocatorRecord(error)))?;
    store.write_record_slot(target, &bytes).map_err(StoreError::Io)?;
    store.flush().map_err(StoreError::Io)?;
    let root = publish_root(store, &current.root, next)?;
    Ok(TransactionSelection { root, allocator_slot: target, allocator: *record })
}

pub fn publish_data_transaction<S: DataStore>(
    store: &S,
    current: &TransactionSelection,
    data_lba: u64,
    data: &[u8; SLOT_BYTES],
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<TransactionSelection, StoreError<S::Error>> {
    transaction_target(current, next, record).map_err(StoreError::Format)?;
    if next.root_lba != data_lba {
        return Err(StoreError::Format(FormatError::DataRootMismatch));
    }
    store.write_data(data_lba, data).map_err(StoreError::Io)?;
    store.flush().map_err(StoreError::Io)?;
    publish_transaction(store, current, next, record)
}

pub fn stage_data_object<S: DataStore>(
    store: &S,
    current: &TransactionSelection,
    data_lba: u64,
    payload_bytes: u32,
    payload: &[u8],
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<writeback::StagedObject, StoreError<S::Error>> {
    transaction_target(current, next, record).map_err(StoreError::Format)?;
    if next.root_lba != data_lba || next.root_generation != record.generation {
        return Err(StoreError::Format(FormatError::DataRootMismatch));
    }
    let header = data::encode_header(record.generation, payload_bytes, payload)
        .map_err(|error| StoreError::Format(FormatError::DataObject(error)))?;
    let payload_lba = data_lba.checked_add(1)
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::TooLarge)))?;
    store.write_data(data_lba, &header).map_err(StoreError::Io)?;
    store.write_data(payload_lba, payload).map_err(StoreError::Io)?;
    let staged_bytes = u64::try_from(payload.len())
        .map_err(|_| StoreError::Format(FormatError::DataObject(DataError::TooLarge)))?;
    Ok(writeback::StagedObject {
        data_lba,
        payload_bytes,
        staged_bytes,
        next: *next,
        record: *record,
    })
}

pub fn publish_data_object_transaction<S: DataStore>(
    store: &S,
    current: &TransactionSelection,
    data_lba: u64,
    payload_bytes: u32,
    payload: &[u8],
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<TransactionSelection, StoreError<S::Error>> {
    let staged = stage_data_object(store, current, data_lba, payload_bytes, payload, next, record)?;
    writeback::commit_staged_object(store, current, &staged)
}

pub fn read_data_object<S: DataStore>(
    store: &S,
    root_lba: u64,
    generation: u64,
    payload: &mut [u8],
) -> Result<data::DataHeader, StoreError<S::Error>> {
    let mut header_bytes = [0u8; SLOT_BYTES];
    store.read_data(root_lba, &mut header_bytes).map_err(StoreError::Io)?;
    let header = data::decode_header(&header_bytes)
        .map_err(|error| StoreError::Format(FormatError::DataObject(error)))?;
    if header.generation != generation {
        return Err(StoreError::Format(FormatError::DataObject(DataError::Generation)));
    }
    let expected_len = usize::try_from(header.payload_sectors)
        .ok()
        .and_then(|sectors| sectors.checked_mul(SLOT_BYTES))
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::Length)))?;
    if payload.len() != expected_len {
        return Err(StoreError::Format(FormatError::DataObject(DataError::Length)));
    }
    let payload_lba = root_lba.checked_add(1)
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::TooLarge)))?;
    store.read_data(payload_lba, payload).map_err(StoreError::Io)?;
    data::verify_payload(header, payload)
        .map_err(|error| StoreError::Format(FormatError::DataObject(error)))?;
    Ok(header)
}

fn data_object_end(lba: u64, payload_len: usize) -> Result<u64, DataError> {
    let sectors = u64::try_from(payload_len / SLOT_BYTES + 1)
        .map_err(|_| DataError::TooLarge)?;
    lba.checked_add(sectors).ok_or(DataError::TooLarge)
}

pub fn publish_replicated_data_object_transaction<S: DataStore>(
    store: &S,
    current: &TransactionSelection,
    primary_lba: u64,
    replica_lba: u64,
    payload_bytes: u32,
    payload: &[u8],
    next: &Superblock,
    record: &AllocatorRecord,
) -> Result<TransactionSelection, StoreError<S::Error>> {
    transaction_target(current, next, record).map_err(StoreError::Format)?;
    if next.root_lba != primary_lba || next.root_generation != record.generation {
        return Err(StoreError::Format(FormatError::DataRootMismatch));
    }
    let primary_header = data::encode_replicated_header(
        record.generation, payload_bytes, payload, replica_lba,
    ).map_err(|error| StoreError::Format(FormatError::DataObject(error)))?;
    let replica_header = data::encode_replicated_header(
        record.generation, payload_bytes, payload, primary_lba,
    ).map_err(|error| StoreError::Format(FormatError::DataObject(error)))?;
    let primary_end = data_object_end(primary_lba, payload.len())
        .map_err(|error| StoreError::Format(FormatError::DataObject(error)))?;
    let replica_end = data_object_end(replica_lba, payload.len())
        .map_err(|error| StoreError::Format(FormatError::DataObject(error)))?;
    if primary_lba == replica_lba
        || (primary_lba < replica_end && replica_lba < primary_end)
    {
        return Err(StoreError::Format(FormatError::DataObject(DataError::ReplicaMismatch)));
    }
    let primary_payload_lba = primary_lba.checked_add(1)
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::TooLarge)))?;
    let replica_payload_lba = replica_lba.checked_add(1)
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::TooLarge)))?;
    store.write_data(primary_lba, &primary_header).map_err(StoreError::Io)?;
    store.write_data(primary_payload_lba, payload).map_err(StoreError::Io)?;
    store.write_data(replica_lba, &replica_header).map_err(StoreError::Io)?;
    store.write_data(replica_payload_lba, payload).map_err(StoreError::Io)?;
    store.flush().map_err(StoreError::Io)?;
    publish_transaction(store, current, next, record)
}

pub fn read_replicated_data_object<S: DataStore>(
    store: &S,
    root_lba: u64,
    generation: u64,
    primary_payload: &mut [u8],
    replica_payload: &mut [u8],
) -> Result<(data::DataHeader, data::DataHeader), StoreError<S::Error>> {
    let mut primary_bytes = [0u8; SLOT_BYTES];
    store.read_data(root_lba, &mut primary_bytes).map_err(StoreError::Io)?;
    let primary = data::decode_header(&primary_bytes)
        .map_err(|_| StoreError::Format(FormatError::DataObject(DataError::PrimaryHeader)))?;
    if primary.version != data::VERSION_REPLICATED
        || primary.replica_lba == 0 || primary.replica_lba == root_lba
    {
        return Err(StoreError::Format(FormatError::DataObject(DataError::ReplicaMismatch)));
    }
    let mut replica_bytes = [0u8; SLOT_BYTES];
    store.read_data(primary.replica_lba, &mut replica_bytes).map_err(StoreError::Io)?;
    let replica = data::decode_header(&replica_bytes)
        .map_err(|_| StoreError::Format(FormatError::DataObject(DataError::ReplicaHeader)))?;
    if replica.version != data::VERSION_REPLICATED
        || replica.replica_lba != root_lba
        || primary.generation != replica.generation
        || primary.payload_bytes != replica.payload_bytes
        || primary.payload_sectors != replica.payload_sectors
        || primary.payload_crc32c != replica.payload_crc32c
    {
        return Err(StoreError::Format(FormatError::DataObject(DataError::ReplicaMismatch)));
    }
    if primary.generation != generation {
        return Err(StoreError::Format(FormatError::DataObject(DataError::Generation)));
    }
    let expected_len = usize::try_from(primary.payload_sectors)
        .ok()
        .and_then(|sectors| sectors.checked_mul(SLOT_BYTES))
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::Length)))?;
    if primary_payload.len() != expected_len || replica_payload.len() != expected_len {
        return Err(StoreError::Format(FormatError::DataObject(DataError::Length)));
    }
    let primary_payload_lba = root_lba.checked_add(1)
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::TooLarge)))?;
    let replica_payload_lba = primary.replica_lba.checked_add(1)
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::TooLarge)))?;
    store.read_data(primary_payload_lba, primary_payload).map_err(StoreError::Io)?;
    store.read_data(replica_payload_lba, replica_payload).map_err(StoreError::Io)?;
    data::verify_payload(primary, primary_payload)
        .map_err(|_| StoreError::Format(FormatError::DataObject(DataError::PrimaryPayload)))?;
    data::verify_payload(replica, replica_payload)
        .map_err(|_| StoreError::Format(FormatError::DataObject(DataError::ReplicaPayload)))?;
    Ok((primary, replica))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrubResult {
    Clean,
    PrimaryRepaired,
    ReplicaRepaired,
}

pub fn scrub_replicated_data_object<S: DataStore>(
    store: &S,
    root_lba: u64,
    generation: u64,
    primary_payload: &mut [u8],
    replica_payload: &mut [u8],
) -> Result<ScrubResult, StoreError<S::Error>> {
    let mut primary_bytes = [0u8; SLOT_BYTES];
    store.read_data(root_lba, &mut primary_bytes).map_err(StoreError::Io)?;
    let primary = data::decode_header(&primary_bytes)
        .map_err(|_| StoreError::Format(FormatError::DataObject(DataError::PrimaryHeader)))?;
    if primary.version != data::VERSION_REPLICATED
        || primary.replica_lba == 0 || primary.replica_lba == root_lba
    {
        return Err(StoreError::Format(FormatError::DataObject(DataError::ReplicaMismatch)));
    }
    if primary.generation != generation {
        return Err(StoreError::Format(FormatError::DataObject(DataError::Generation)));
    }
    let expected_len = usize::try_from(primary.payload_sectors)
        .ok()
        .and_then(|sectors| sectors.checked_mul(SLOT_BYTES))
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::Length)))?;
    if primary_payload.len() != expected_len || replica_payload.len() != expected_len {
        return Err(StoreError::Format(FormatError::DataObject(DataError::Length)));
    }
    let primary_payload_lba = root_lba.checked_add(1)
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::TooLarge)))?;
    let replica_payload_lba = primary.replica_lba.checked_add(1)
        .ok_or(StoreError::Format(FormatError::DataObject(DataError::TooLarge)))?;
    store.read_data(primary_payload_lba, primary_payload).map_err(StoreError::Io)?;
    let primary_ok = data::verify_payload(primary, primary_payload).is_ok();
    let mut replica_bytes = [0u8; SLOT_BYTES];
    store.read_data(primary.replica_lba, &mut replica_bytes).map_err(StoreError::Io)?;
    let replica = match data::decode_header(&replica_bytes) {
        Ok(replica) => replica,
        Err(_) => {
            if !primary_ok {
                return Err(StoreError::Format(FormatError::DataObject(DataError::PrimaryPayload)));
            }
            let repaired = data::encode_replicated_header(
                primary.generation, primary.payload_bytes, primary_payload, root_lba,
            ).map_err(|error| StoreError::Format(FormatError::DataObject(error)))?;
            store.write_data(primary.replica_lba, &repaired).map_err(StoreError::Io)?;
            store.write_data(replica_payload_lba, primary_payload).map_err(StoreError::Io)?;
            store.flush().map_err(StoreError::Io)?;
            replica_payload.copy_from_slice(primary_payload);
            return Ok(ScrubResult::ReplicaRepaired);
        }
    };
    if replica.version != data::VERSION_REPLICATED
        || replica.replica_lba != root_lba
        || primary.generation != replica.generation
        || primary.payload_bytes != replica.payload_bytes
        || primary.payload_sectors != replica.payload_sectors
        || primary.payload_crc32c != replica.payload_crc32c
    {
        return Err(StoreError::Format(FormatError::DataObject(DataError::ReplicaMismatch)));
    }
    store.read_data(replica_payload_lba, replica_payload).map_err(StoreError::Io)?;
    let replica_ok = data::verify_payload(replica, replica_payload).is_ok();
    match (primary_ok, replica_ok) {
        (true, true) => Ok(ScrubResult::Clean),
        (true, false) => {
            store.write_data(replica_payload_lba, primary_payload).map_err(StoreError::Io)?;
            store.flush().map_err(StoreError::Io)?;
            replica_payload.copy_from_slice(primary_payload);
            Ok(ScrubResult::ReplicaRepaired)
        }
        (false, true) => {
            store.write_data(primary_payload_lba, replica_payload).map_err(StoreError::Io)?;
            store.flush().map_err(StoreError::Io)?;
            primary_payload.copy_from_slice(replica_payload);
            Ok(ScrubResult::PrimaryRepaired)
        }
        (false, false) => Err(StoreError::Format(FormatError::DataObject(DataError::BothPayload))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::writeback::WritebackQueue;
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

    fn allocator_record(slot: Slot, generation: u64, used: u32) -> AllocatorRecord {
        let mut bitmap = [0u64; alloc::BITMAP_WORDS];
        for block in 0..used {
            bitmap[block as usize / 64] |= 1u64 << (block % 64);
        }
        AllocatorRecord { slot, generation, used, bitmap }
    }

    fn seed_pair(store: &MemStore) -> TransactionSelection {
        let root = Superblock { root_generation: 7, ..sample() };
        let record = allocator_record(Slot::A, 7, 3);
        must(store.write_slot(Slot::A, &encoded(&root)));
        let mut sector = [0u8; SLOT_BYTES];
        must(alloc::encode_record_sector(&record, &mut sector));
        must(store.write_record_slot(Slot::A, &sector));
        store.event_count.set(0);
        store.flushes.set(0);
        store.writes.set(0);
        must(read_transaction(store))
    }

    fn next_pair() -> (Superblock, AllocatorRecord) {
        (
            Superblock { generation: 8, root_lba: 0x9999, root_generation: 8, ..sample() },
            allocator_record(Slot::B, 8, 5),
        )
    }

    fn payload600() -> [u8; 1024] {
        let mut payload = [0u8; 1024];
        payload[..600].fill(0x5a);
        payload
    }

    fn replica_fixture(store: &MemStore) -> (Superblock, AllocatorRecord, [u8; 1024]) {
        let current = seed_pair(store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let payload = payload600();
        must(publish_replicated_data_object_transaction(store, &current, 4, 7, 600, &payload, &next, &record));
        (next, record, payload)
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
        slots: RefCell<[u8; SLOT_BYTES * 10]>,
        events: RefCell<[u8; 16]>,
        event_count: Cell<usize>,
        flushes: Cell<usize>,
        writes: Cell<usize>,
        flush_write_count: Cell<usize>,
        fail_write: Cell<bool>,
        fail_root_write: Cell<bool>,
        fail_data_write: Cell<bool>,
        fail_flush_at: Cell<Option<usize>>,
    }

    impl MemStore {
        fn new() -> Self {
            Self {
                slots: RefCell::new([0u8; SLOT_BYTES * 10]),
                events: RefCell::new([0u8; 16]),
                event_count: Cell::new(0),
                flushes: Cell::new(0),
                writes: Cell::new(0),
                flush_write_count: Cell::new(0),
                fail_write: Cell::new(false),
                fail_root_write: Cell::new(false),
                fail_data_write: Cell::new(false),
                fail_flush_at: Cell::new(None),
            }
        }

        fn range(&self, slot: Slot) -> core::ops::Range<usize> {
            match slot {
                Slot::A => 0..SLOT_BYTES,
                Slot::B => SLOT_BYTES..SLOT_BYTES * 2,
            }
        }

        fn record_range(&self, slot: Slot) -> core::ops::Range<usize> {
            match slot {
                Slot::A => SLOT_BYTES * 2..SLOT_BYTES * 3,
                Slot::B => SLOT_BYTES * 3..SLOT_BYTES * 4,
            }
        }

        fn event(&self, kind: u8) {
            let index = self.event_count.get();
            assert!(index < self.events.borrow().len(), "event log overflow");
            self.events.borrow_mut()[index] = kind;
            self.event_count.set(index + 1);
        }

        fn events(&self) -> [u8; 16] {
            *self.events.borrow()
        }
    }

    impl Store for MemStore {
        fn read_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], Self::Error> {
            let range = self.range(slot);
            let mut out = [0u8; SLOT_BYTES];
            out.copy_from_slice(&self.slots.borrow()[range]);
            Ok(out)
        }

        fn write_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Self::Error> {
            self.event(1);
            if self.fail_write.get() || self.fail_root_write.get() {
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
            self.event(3);
            if self.fail_flush_at.get() == Some(self.flushes.get()) {
                Err("flush failed")
            } else {
                Ok(())
            }
        }
    }

    impl RecordStore for MemStore {
        fn read_record_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], Self::Error> {
            let range = self.record_range(slot);
            let mut out = [0u8; SLOT_BYTES];
            out.copy_from_slice(&self.slots.borrow()[range]);
            Ok(out)
        }

        fn write_record_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Self::Error> {
            self.event(2);
            if self.fail_write.get() {
                return Err("write failed");
            }
            let range = self.record_range(slot);
            self.slots.borrow_mut()[range].copy_from_slice(bytes);
            self.writes.set(self.writes.get() + 1);
            Ok(())
        }
    }

    impl BlockData for MemStore {
        type Error = &'static str;

        fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Self::Error> {
            let start = usize::try_from(lba).ok().and_then(|lba| lba.checked_mul(SLOT_BYTES))
                .ok_or("data lba")?;
            let end = start.checked_add(bytes.len()).ok_or("data lba")?;
            let slots = self.slots.borrow();
            let source = slots.get(start..end).ok_or("data lba")?;
            bytes.copy_from_slice(source);
            Ok(())
        }

        fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Self::Error> {
            self.event(4);
            if bytes.is_empty() || bytes.len() % SLOT_BYTES != 0 || lba < 4 {
                return Err("data shape");
            }
            let start = usize::try_from(lba).ok().and_then(|lba| lba.checked_mul(SLOT_BYTES))
                .ok_or("data lba")?;
            let end = start.checked_add(bytes.len()).ok_or("data lba")?;
            if end > SLOT_BYTES * 10 {
                return Err("data lba");
            }
            if self.fail_data_write.get() {
                return Err("data write failed");
            }
            self.slots.borrow_mut()[start..end].copy_from_slice(bytes);
            self.writes.set(self.writes.get() + 1);
            Ok(())
        }
    }

    impl DataStore for MemStore {}

    struct PowerCutStore {
        visible: RefCell<[u8; SLOT_BYTES * 6]>,
        persisted: RefCell<[u8; SLOT_BYTES * 6]>,
        operations: Cell<usize>,
        cut_after: Cell<Option<usize>>,
    }

    impl PowerCutStore {
        fn new() -> Self {
            Self {
                visible: RefCell::new([0u8; SLOT_BYTES * 6]),
                persisted: RefCell::new([0u8; SLOT_BYTES * 6]),
                operations: Cell::new(0),
                cut_after: Cell::new(None),
            }
        }

        fn operation(&self) -> Result<(), &'static str> {
            let operation = self.operations.get() + 1;
            self.operations.set(operation);
            if self.cut_after.get() == Some(operation) { Err("power cut") } else { Ok(()) }
        }

        fn write_visible(&self, lba: u64, bytes: &[u8]) -> Result<(), &'static str> {
            let start = usize::try_from(lba).ok().and_then(|lba| lba.checked_mul(SLOT_BYTES))
                .ok_or("lba")?;
            let end = start.checked_add(bytes.len()).ok_or("lba")?;
            self.visible.borrow_mut().get_mut(start..end).ok_or("lba")?.copy_from_slice(bytes);
            self.operation()
        }

        fn read_persisted(&self, lba: u64, bytes: &mut [u8]) -> Result<(), &'static str> {
            let start = usize::try_from(lba).ok().and_then(|lba| lba.checked_mul(SLOT_BYTES))
                .ok_or("lba")?;
            let end = start.checked_add(bytes.len()).ok_or("lba")?;
            let persisted = self.persisted.borrow();
            let source = persisted.get(start..end).ok_or("lba")?;
            bytes.copy_from_slice(source);
            Ok(())
        }
    }

    impl BlockData for PowerCutStore {
        type Error = &'static str;

        fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Self::Error> {
            if lba < 4 { return Err("data lba"); }
            self.read_persisted(lba, bytes)
        }

        fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Self::Error> {
            if lba < 4 { return Err("data lba"); }
            self.write_visible(lba, bytes)
        }
    }

    impl Store for PowerCutStore {
        fn read_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], Self::Error> {
            let mut bytes = [0u8; SLOT_BYTES];
            self.read_persisted(match slot { Slot::A => 0, Slot::B => 1 }, &mut bytes)?;
            Ok(bytes)
        }

        fn write_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Self::Error> {
            self.write_visible(match slot { Slot::A => 0, Slot::B => 1 }, bytes)
        }

        fn flush(&self) -> Result<(), Self::Error> {
            self.persisted.borrow_mut().copy_from_slice(&*self.visible.borrow());
            self.operation()
        }
    }

    impl RecordStore for PowerCutStore {
        fn read_record_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], Self::Error> {
            let mut bytes = [0u8; SLOT_BYTES];
            self.read_persisted(match slot { Slot::A => 2, Slot::B => 3 }, &mut bytes)?;
            Ok(bytes)
        }

        fn write_record_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Self::Error> {
            self.write_visible(match slot { Slot::A => 2, Slot::B => 3 }, bytes)
        }
    }

    impl DataStore for PowerCutStore {}

    fn seed_power_cut(store: &PowerCutStore) -> TransactionSelection {
        let root = Superblock { root_generation: 7, ..sample() };
        let record = allocator_record(Slot::A, 7, 3);
        let root_bytes = encoded(&root);
        let mut record_bytes = [0u8; SLOT_BYTES];
        alloc::encode_record_sector(&record, &mut record_bytes).unwrap();
        for (lba, bytes) in [(0, &root_bytes[..]), (2, &record_bytes[..])] {
            let start = lba * SLOT_BYTES;
            store.visible.borrow_mut()[start..start + SLOT_BYTES].copy_from_slice(bytes);
            store.persisted.borrow_mut()[start..start + SLOT_BYTES].copy_from_slice(bytes);
        }
        store.operations.set(0);
        TransactionSelection {
            root: Selection { slot: Slot::A, superblock: root, reason: SelectionReason::Latest },
            allocator_slot: Slot::A,
            allocator: record,
        }
    }

    #[test]
    fn hundred_thousand_modeled_power_cuts_leave_a_paired_root() {
        let store = PowerCutStore::new();
        let (next, record) = next_pair();
        for iteration in 0..if cfg!(miri) { 100 } else { 100_000 } {
            let current = seed_power_cut(&store);
            store.cut_after.set(Some(iteration % 4 + 1));
            assert!(publish_transaction(&store, &current, &next, &record).is_err());
            let recovered = must(read_transaction(&store));
            assert!(matches!(recovered.root.slot, Slot::A | Slot::B));
            if recovered.root.slot == Slot::A {
                assert_eq!(recovered.root.superblock.generation, 7);
                assert_eq!(recovered.allocator.generation, 7);
            } else {
                assert_eq!(recovered.root.superblock.generation, 8);
                assert_eq!(recovered.allocator.generation, 8);
            }
        }
    }

    #[test]
    fn power_cut_control_rejects_unpaired_metadata() {
        let store = PowerCutStore::new();
        seed_power_cut(&store);
        store.persisted.borrow_mut()[0] = 0;
        store.persisted.borrow_mut()[SLOT_BYTES * 2] = 0;
        let root = encoded(&Superblock { generation: 8, root_generation: 8, ..sample() });
        store.persisted.borrow_mut()[SLOT_BYTES..SLOT_BYTES * 2].copy_from_slice(&root);
        assert_eq!(read_transaction(&store), Err(StoreError::Format(FormatError::AllocatorMismatch)));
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
        store.fail_flush_at.set(Some(1));
        let next = Superblock { generation: 8, ..sample() };
        assert_eq!(publish_root(&store, &current, &next), Err(StoreError::Io("flush failed")));
        assert_eq!(store.flushes.get(), 1);
    }

    #[test]
    fn transaction_publish_orders_record_flush_root_flush() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let published = must(publish_transaction(&store, &current, &next, &record));
        assert_eq!(published.root.slot, Slot::B);
        assert_eq!(published.allocator, record);
        assert_eq!(&store.events()[..4], &[2, 3, 1, 3]);
        assert_eq!(store.event_count.get(), 4);
        assert_eq!(store.flushes.get(), 2);
        assert_eq!(must(read_transaction(&store)), published);
    }

    #[test]
    fn transaction_rejects_unpaired_or_mismatched_metadata() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let mismatched = Superblock { root_generation: 8, ..sample() };
        must(store.write_slot(Slot::A, &encoded(&mismatched)));
        assert_eq!(read_transaction(&store), Err(StoreError::Format(FormatError::AllocatorMismatch)));
        assert_eq!(current.root.superblock.root_generation, current.allocator.generation);
    }

    #[test]
    fn transaction_rejects_inconsistent_record_shape() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let mut sector = [0u8; SLOT_BYTES];
        must(alloc::encode_record_sector(
            &AllocatorRecord { used: 4, ..current.allocator },
            &mut sector,
        ));
        must(store.write_record_slot(Slot::A, &sector));
        assert_eq!(read_transaction(&store), Err(StoreError::Format(FormatError::AllocatorMismatch)));
    }

    #[test]
    fn torn_root_or_record_falls_back_to_paired_old_transaction() {
        for tear_root in [false, true] {
            let store = MemStore::new();
            let current = seed_pair(&store);
            let (next, record) = next_pair();
            must(publish_transaction(&store, &current, &next, &record));
            if tear_root {
                let mut bytes = must(store.read_slot(Slot::B));
                bytes[300] ^= 0x80;
                must(store.write_slot(Slot::B, &bytes));
            } else {
                let mut bytes = must(store.read_record_slot(Slot::B));
                bytes[200] = 1;
                must(store.write_record_slot(Slot::B, &bytes));
            }
            let recovered = must(read_transaction(&store));
            assert_eq!(recovered.root.slot, Slot::A);
            assert_eq!(recovered.root.reason, SelectionReason::Fallback);
            assert_eq!(recovered.allocator.generation, 7);
        }
    }

    #[test]
    fn equal_generation_transaction_conflict_is_rejected() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        must(store.write_slot(Slot::B, &encoded(&current.root.superblock)));
        let mut sector = [0u8; SLOT_BYTES];
        must(alloc::encode_record_sector(&allocator_record(Slot::B, 7, 4), &mut sector));
        must(store.write_record_slot(Slot::B, &sector));
        assert_eq!(read_transaction(&store), Err(StoreError::Format(FormatError::GenerationConflict)));
    }

    #[test]
    fn transaction_record_write_failure_prevents_flush_and_root_write() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        store.fail_write.set(true);
        assert_eq!(publish_transaction(&store, &current, &next, &record), Err(StoreError::Io("write failed")));
        assert_eq!(&store.events()[..1], &[2]);
        assert_eq!(store.event_count.get(), 1);
        assert_eq!(store.flushes.get(), 0);
        assert_eq!(must(read_transaction(&store)), current);
    }

    #[test]
    fn transaction_first_flush_failure_prevents_root_write() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        store.fail_flush_at.set(Some(1));
        assert_eq!(publish_transaction(&store, &current, &next, &record), Err(StoreError::Io("flush failed")));
        assert_eq!(&store.events()[..2], &[2, 3]);
        assert_eq!(store.event_count.get(), 2);
        assert_eq!(must(read_transaction(&store)), current);
    }

    #[test]
    fn transaction_root_write_failure_keeps_old_pair() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        store.fail_root_write.set(true);
        assert_eq!(publish_transaction(&store, &current, &next, &record), Err(StoreError::Io("write failed")));
        assert_eq!(&store.events()[..3], &[2, 3, 1]);
        assert_eq!(must(read_transaction(&store)), current);
    }

    #[test]
    fn transaction_second_flush_failure_is_not_commit() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        store.fail_flush_at.set(Some(2));
        assert_eq!(publish_transaction(&store, &current, &next, &record), Err(StoreError::Io("flush failed")));
        assert_eq!(&store.events()[..4], &[2, 3, 1, 3]);
        assert_eq!(store.flushes.get(), 2);
    }

    #[test]
    fn transaction_rejects_nonincreasing_or_mismatched_next_state_before_io() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let forged = TransactionSelection {
            allocator: AllocatorRecord { slot: Slot::B, ..current.allocator },
            ..current
        };
        assert_eq!(
            publish_transaction(&store, &forged, &next, &record),
            Err(StoreError::Format(FormatError::AllocatorMismatch))
        );
        assert_eq!(
            publish_transaction(&store, &current, &next, &AllocatorRecord { generation: 7, ..record }),
            Err(StoreError::Format(FormatError::AllocatorGeneration))
        );
        assert_eq!(
            publish_transaction(&store, &current, &next, &AllocatorRecord { slot: Slot::A, ..record }),
            Err(StoreError::Format(FormatError::AllocatorSlot))
        );
        assert_eq!(
            publish_transaction(&store, &current, &next, &AllocatorRecord { used: 4, ..record }),
            Err(StoreError::Format(FormatError::AllocatorMismatch))
        );
        assert_eq!(
            publish_transaction(&store, &current, &Superblock { root_generation: 9, ..next }, &record),
            Err(StoreError::Format(FormatError::AllocatorMismatch))
        );
        assert_eq!(
            publish_transaction(&store, &current, &Superblock { generation: 7, ..next }, &record),
            Err(StoreError::Format(FormatError::GenerationNotNewer))
        );
        assert_eq!(store.event_count.get(), 0);
    }

    #[test]
    fn data_transaction_orders_data_flush_record_flush_root_flush() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let data = [0x5a; SLOT_BYTES];
        let published = must(publish_data_transaction(&store, &current, 4, &data, &next, &record));
        assert_eq!(&store.events()[..6], &[4, 3, 2, 3, 1, 3]);
        assert_eq!(store.event_count.get(), 6);
        assert_eq!(store.flushes.get(), 3);
        assert_eq!(&store.slots.borrow()[SLOT_BYTES * 4..SLOT_BYTES * 5], &data);
        assert_eq!(must(read_transaction(&store)), published);
    }

    #[test]
    fn data_write_failure_prevents_all_flushes_and_metadata() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        store.fail_data_write.set(true);
        assert_eq!(
            publish_data_transaction(&store, &current, 4, &[0x5a; SLOT_BYTES], &next, &record),
            Err(StoreError::Io("data write failed"))
        );
        assert_eq!(&store.events()[..1], &[4]);
        assert_eq!(store.flushes.get(), 0);
        assert_eq!(must(read_transaction(&store)), current);
    }

    #[test]
    fn data_flush_failure_prevents_record_and_root_writes() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        store.fail_flush_at.set(Some(1));
        assert_eq!(
            publish_data_transaction(&store, &current, 4, &[0x5a; SLOT_BYTES], &next, &record),
            Err(StoreError::Io("flush failed"))
        );
        assert_eq!(&store.events()[..2], &[4, 3]);
        assert_eq!(store.flushes.get(), 1);
        assert_eq!(must(read_transaction(&store)), current);
    }

    #[test]
    fn data_transaction_rejects_root_not_bound_to_data_before_io() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        assert_eq!(
            publish_data_transaction(&store, &current, 4, &[0x5a; SLOT_BYTES], &next, &record),
            Err(StoreError::Format(FormatError::DataRootMismatch))
        );
        assert_eq!(store.event_count.get(), 0);
    }

    #[test]
    fn data_object_publish_and_read_verify_multisector_payload() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let payload = payload600();
        let published = must(publish_data_object_transaction(
            &store, &current, 4, 600, &payload, &next, &record,
        ));
        assert_eq!(&store.events()[..7], &[4, 4, 3, 2, 3, 1, 3]);
        assert_eq!(store.flushes.get(), 3);
        let mut readback = [0u8; 1024];
        let header = must(read_data_object(&store, 4, 8, &mut readback));
        assert_eq!(header.payload_bytes, 600);
        assert_eq!(header.payload_sectors, 2);
        assert_eq!(readback, payload);
        assert_eq!(must(read_transaction(&store)), published);
    }

    #[test]
    fn data_object_read_rejects_payload_corruption_and_wrong_generation() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let payload = payload600();
        must(publish_data_object_transaction(&store, &current, 4, 600, &payload, &next, &record));
        let mut corrupted = payload;
        corrupted[700] = 1;
        must(store.write_data(5, &corrupted));
        let mut readback = [0u8; 1024];
        assert_eq!(
            read_data_object(&store, 4, 8, &mut readback),
            Err(StoreError::Format(FormatError::DataObject(DataError::Padding)))
        );
        assert_eq!(
            read_data_object(&store, 4, 9, &mut readback),
            Err(StoreError::Format(FormatError::DataObject(DataError::Generation)))
        );
        assert_eq!(
            read_data_object(&store, 4, 8, &mut readback[..512]),
            Err(StoreError::Format(FormatError::DataObject(DataError::Length)))
        );
    }

    #[test]
    fn staging_writes_object_without_flush_or_commit() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        store.event_count.set(0);
        store.flushes.set(0);
        let staged = must(stage_data_object(&store, &current, 4, 600, &payload600(), &next, &record));
        assert_eq!(staged.staged_bytes, 1024);
        assert_eq!(&store.events()[..2], &[4, 4]);
        assert_eq!(store.flushes.get(), 0);
        assert_eq!(must(read_transaction(&store)), current);
    }

    #[test]
    fn writeback_queue_enforces_watermarks_and_capacity() {
        assert_eq!(WritebackQueue::<2>::new(0, 1).err(), Some(writeback::QueueError::InvalidWatermarks));
        assert_eq!(WritebackQueue::<2>::new(2, 1).err(), Some(writeback::QueueError::InvalidWatermarks));
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let staged = must(stage_data_object(&store, &current, 4, 600, &payload600(), &next, &record));
        let mut queue = WritebackQueue::<3>::new(1024, 1536).unwrap();
        assert!(!queue.writeback_needed());
        must(queue.enqueue(staged));
        assert!(queue.writeback_needed());
        assert!(!queue.backpressured());
        assert_eq!(queue.enqueue(staged), Err(writeback::QueueError::Backpressure));
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.dirty_bytes(), 1024);
        let mut full = WritebackQueue::<1>::new(1, 1024).unwrap();
        must(full.enqueue(staged));
        assert!(full.backpressured());
        assert_eq!(full.enqueue(staged), Err(writeback::QueueError::Full));
    }

    #[test]
    fn writeback_pump_commits_fifo_and_reduces_dirty_bytes() {
        let store = MemStore::new();
        let mut current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let staged = must(stage_data_object(&store, &current, 4, 600, &payload600(), &next, &record));
        let mut queue = WritebackQueue::<2>::new(1024, 2048).unwrap();
        must(queue.enqueue(staged));
        let committed = must(queue.pump(&store, &mut current)).unwrap();
        assert_eq!(committed.root.slot, Slot::B);
        assert_eq!(current, committed);
        assert!(queue.is_empty());
        assert_eq!(queue.dirty_bytes(), 0);
        assert_eq!(must(queue.pump(&store, &mut current)), None);
    }

    #[test]
    fn writeback_pump_failure_retains_front_for_retry() {
        let store = MemStore::new();
        let mut current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let staged = must(stage_data_object(&store, &current, 4, 600, &payload600(), &next, &record));
        let mut queue = WritebackQueue::<2>::new(1024, 2048).unwrap();
        must(queue.enqueue(staged));
        store.fail_flush_at.set(Some(1));
        assert_eq!(queue.pump(&store, &mut current), Err(StoreError::Io("flush failed")));
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.dirty_bytes(), 1024);
        assert_eq!(must(read_transaction(&store)), current);
        store.fail_flush_at.set(None);
        assert!(queue.pump(&store, &mut current).is_ok());
        assert!(queue.is_empty());
    }

    #[test]
    fn writeback_queue_commits_a_two_object_chain_in_order() {
        let store = MemStore::new();
        let mut current = seed_pair(&store);
        let (next_b, record_b) = next_pair();
        let next_b = Superblock { root_lba: 4, ..next_b };
        let first = must(stage_data_object(&store, &current, 4, 600, &payload600(), &next_b, &record_b));
        let middle = TransactionSelection {
            root: Selection { slot: Slot::B, superblock: next_b, reason: SelectionReason::Latest },
            allocator_slot: Slot::B,
            allocator: record_b,
        };
        let next_a = Superblock { generation: 9, root_lba: 7, root_generation: 9, ..sample() };
        let record_a = allocator_record(Slot::A, 9, 6);
        let second = must(stage_data_object(&store, &middle, 7, 600, &payload600(), &next_a, &record_a));
        let mut queue = WritebackQueue::<2>::new(1024, 2048).unwrap();
        must(queue.enqueue(first));
        must(queue.enqueue(second));
        assert_eq!(queue.dirty_bytes(), 2048);
        assert!(queue.pump(&store, &mut current).is_ok());
        assert_eq!(current.root.slot, Slot::B);
        assert_eq!(queue.dirty_bytes(), 1024);
        assert!(queue.pump(&store, &mut current).is_ok());
        assert_eq!(current.root.slot, Slot::A);
        assert_eq!(current.root.superblock.root_lba, 7);
        assert!(queue.is_empty());
    }

    #[test]
    fn replicated_data_object_publish_and_read_verify_both_copies() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let payload = payload600();
        let published = must(publish_replicated_data_object_transaction(
            &store, &current, 4, 7, 600, &payload, &next, &record,
        ));
        assert_eq!(&store.events()[..9], &[4, 4, 4, 4, 3, 2, 3, 1, 3]);
        assert_eq!(store.flushes.get(), 3);
        let mut primary = [0u8; 1024];
        let mut replica = [0u8; 1024];
        let (primary_header, replica_header) = must(read_replicated_data_object(
            &store, 4, 8, &mut primary, &mut replica,
        ));
        assert_eq!(primary_header.replica_lba, 7);
        assert_eq!(replica_header.replica_lba, 4);
        assert_eq!(primary, payload);
        assert_eq!(replica, payload);
        assert_eq!(
            read_replicated_data_object(&store, 4, 9, &mut primary, &mut replica),
            Err(StoreError::Format(FormatError::DataObject(DataError::Generation)))
        );
        assert_eq!(must(read_transaction(&store)), published);
    }

    #[test]
    fn replicated_read_classifies_primary_and_replica_payload_corruption() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let payload = payload600();
        must(publish_replicated_data_object_transaction(&store, &current, 4, 7, 600, &payload, &next, &record));
        let mut primary = [0u8; 1024];
        let mut replica = [0u8; 1024];
        let mut corrupted = payload;
        corrupted[300] ^= 1;
        must(store.write_data(5, &corrupted));
        assert_eq!(
            read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
            Err(StoreError::Format(FormatError::DataObject(DataError::PrimaryPayload)))
        );
        must(store.write_data(5, &payload));
        corrupted = payload;
        corrupted[800] ^= 1;
        must(store.write_data(8, &corrupted));
        assert_eq!(
            read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
            Err(StoreError::Format(FormatError::DataObject(DataError::ReplicaPayload)))
        );
    }

    #[test]
    fn replicated_read_classifies_header_corruption_and_mismatch() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let payload = payload600();
        must(publish_replicated_data_object_transaction(&store, &current, 4, 7, 600, &payload, &next, &record));
        let mut primary = [0u8; 1024];
        let mut replica = [0u8; 1024];
        let mut header = [0u8; SLOT_BYTES];
        must(store.read_data(4, &mut header));
        header[300] ^= 1;
        must(store.write_data(4, &header));
        assert_eq!(
            read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
            Err(StoreError::Format(FormatError::DataObject(DataError::PrimaryHeader)))
        );
        let good_primary = data::encode_replicated_header(8, 600, &payload, 7).unwrap();
        must(store.write_data(4, &good_primary));
        let mut header = [0u8; SLOT_BYTES];
        must(store.read_data(7, &mut header));
        header[300] ^= 1;
        must(store.write_data(7, &header));
        assert_eq!(
            read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
            Err(StoreError::Format(FormatError::DataObject(DataError::ReplicaHeader)))
        );
        let wrong_generation = data::encode_replicated_header(9, 600, &payload, 4).unwrap();
        must(store.write_data(7, &wrong_generation));
        assert_eq!(
            read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
            Err(StoreError::Format(FormatError::DataObject(DataError::ReplicaMismatch)))
        );
    }

    #[test]
    fn replicated_publish_rejects_overlap_and_data_flush_failure() {
        let store = MemStore::new();
        let current = seed_pair(&store);
        let (next, record) = next_pair();
        let next = Superblock { root_lba: 4, ..next };
        let payload = payload600();
        assert_eq!(
            publish_replicated_data_object_transaction(&store, &current, 4, 5, 600, &payload, &next, &record),
            Err(StoreError::Format(FormatError::DataObject(DataError::ReplicaMismatch)))
        );
        assert_eq!(store.event_count.get(), 0);
        store.fail_flush_at.set(Some(1));
        assert_eq!(
            publish_replicated_data_object_transaction(&store, &current, 4, 7, 600, &payload, &next, &record),
            Err(StoreError::Io("flush failed"))
        );
        assert_eq!(&store.events()[..5], &[4, 4, 4, 4, 3]);
        assert_eq!(must(read_transaction(&store)), current);
    }

    #[test]
    fn scrub_reports_clean_without_writes() {
        let store = MemStore::new();
        replica_fixture(&store);
        store.event_count.set(0);
        let mut primary = [0u8; 1024];
        let mut replica = [0u8; 1024];
        assert_eq!(scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica), Ok(ScrubResult::Clean));
        assert_eq!(store.event_count.get(), 0);
    }

    #[test]
    fn scrub_repairs_primary_and_replica_payload_from_good_copy() {
        for repair_primary in [true, false] {
            let store = MemStore::new();
            let (_, _, payload) = replica_fixture(&store);
            let mut corrupted = payload;
            corrupted[300] ^= 1;
            must(store.write_data(if repair_primary { 5 } else { 8 }, &corrupted));
            let mut primary = [0u8; 1024];
            let mut replica = [0u8; 1024];
            let expected = if repair_primary { ScrubResult::PrimaryRepaired } else { ScrubResult::ReplicaRepaired };
            assert_eq!(scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica), Ok(expected));
            assert_eq!(primary, payload);
            assert_eq!(replica, payload);
            assert!(read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica).is_ok());
        }
    }

    #[test]
    fn scrub_rebuilds_replica_header_from_good_primary() {
        let store = MemStore::new();
        let (_, _, payload) = replica_fixture(&store);
        let mut header = [0u8; SLOT_BYTES];
        must(store.read_data(7, &mut header));
        header[300] ^= 1;
        must(store.write_data(7, &header));
        let mut primary = [0u8; 1024];
        let mut replica = [0u8; 1024];
        assert_eq!(
            scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
            Ok(ScrubResult::ReplicaRepaired)
        );
        assert_eq!(primary, payload);
        assert_eq!(replica, payload);
        assert!(read_replicated_data_object(&store, 4, 8, &mut primary, &mut replica).is_ok());
    }

    #[test]
    fn scrub_refuses_primary_header_loss_and_double_payload_loss() {
        let store = MemStore::new();
        let (_, _, payload) = replica_fixture(&store);
        let mut primary = [0u8; 1024];
        let mut replica = [0u8; 1024];
        let mut header = [0u8; SLOT_BYTES];
        must(store.read_data(4, &mut header));
        header[300] ^= 1;
        must(store.write_data(4, &header));
        assert_eq!(
            scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
            Err(StoreError::Format(FormatError::DataObject(DataError::PrimaryHeader)))
        );
        let good_header = data::encode_replicated_header(8, 600, &payload, 7).unwrap();
        must(store.write_data(4, &good_header));
        let mut corrupted = payload;
        corrupted[300] ^= 1;
        must(store.write_data(5, &corrupted));
        must(store.write_data(8, &corrupted));
        assert_eq!(
            scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
            Err(StoreError::Format(FormatError::DataObject(DataError::BothPayload)))
        );
    }

    #[test]
    fn scrub_repair_flush_failure_is_not_reported_as_repaired() {
        let store = MemStore::new();
        let (_, _, payload) = replica_fixture(&store);
        let mut corrupted = payload;
        corrupted[300] ^= 1;
        must(store.write_data(8, &corrupted));
        store.fail_flush_at.set(Some(store.flushes.get() + 1));
        let mut primary = [0u8; 1024];
        let mut replica = [0u8; 1024];
        assert_eq!(
            scrub_replicated_data_object(&store, 4, 8, &mut primary, &mut replica),
            Err(StoreError::Io("flush failed"))
        );
        assert_eq!(store.flushes.get(), 4);
    }
}
