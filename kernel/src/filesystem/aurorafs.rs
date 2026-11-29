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

#[cfg(feature = "aurorafs-ro")]
pub const PORT: u8 = 2;
#[cfg(feature = "aurorafs-ro")]
const SLOT_A: u64 = 0;
#[cfg(feature = "aurorafs-ro")]
const SLOT_B: u64 = 1;
#[cfg(feature = "aurorafs-ro")]
const RECORD_A: u64 = 2;
#[cfg(feature = "aurorafs-ro")]
const RECORD_B: u64 = 3;

#[cfg(feature = "aurorafs-ro")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuroraEntry {
    pub path: [u8; host_aurorafs::namespace::PATH_FIELD_BYTES],
    pub path_len: u16,
    pub size: u32,
    pub is_dir: bool,
    pub inode_lba: u64,
}

#[cfg(feature = "aurorafs-ro")]
impl AuroraEntry {
    fn from_inode(inode: host_aurorafs::namespace::InodeRecord, lba: u64) -> Result<Self, super::vfs_ro::VfsError> {
        let size = u32::try_from(inode.size_bytes).map_err(|_| super::vfs_ro::VfsError::Aurora)?;
        Ok(Self {
            path: inode.path,
            path_len: inode.path_len,
            size,
            is_dir: inode.kind == host_aurorafs::namespace::EntryKind::Dir,
            inode_lba: lba,
        })
    }

    pub fn path(&self) -> Result<&str, super::vfs_ro::VfsError> {
        core::str::from_utf8(&self.path[..self.path_len as usize])
            .map_err(|_| super::vfs_ro::VfsError::Aurora)
    }

    pub fn basename(&self) -> &[u8] {
        let path = &self.path[..self.path_len as usize];
        if path == b"/" {
            return path;
        }
        path.rsplit(|byte| *byte == b'/').next().unwrap_or(path)
    }
}

#[cfg(feature = "aurorafs-ro")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuroraCursor {
    pub port: u8,
    pub root_lba: u64,
    pub generation: u64,
    pub data_lba: u64,
    pub size: u32,
    pub position: u32,
    pub verifier: host_aurorafs::data::PayloadVerifier,
    /// 成功提交读/seek 时递增；用于拒绝 dup 句柄之间的过期票。
    pub revision: u64,
}

#[cfg(feature = "aurorafs-ro")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuroraDirState {
    pub port: u8,
    pub root_lba: u64,
    pub generation: u64,
    pub inode_lba: u64,
    pub skipped: u32,
    pub exhausted: bool,
    pub revision: u64,
}

#[cfg(feature = "aurorafs-ro")]
#[derive(Debug, Clone, Copy)]
pub enum AuroraOpened {
    File { cursor: AuroraCursor, stat: AuroraEntry },
    Dir { state: AuroraDirState, stat: AuroraEntry },
}

#[cfg(feature = "aurorafs-ro")]
fn aurora_store(disk: &dyn Block) -> Result<BlockStore<'_>, super::vfs_ro::VfsError> {
    BlockStore::new(disk, SLOT_A, SLOT_B, RECORD_A, RECORD_B)
        .map_err(|_| super::vfs_ro::VfsError::Aurora)
}

#[cfg(feature = "aurorafs-ro")]
fn map_namespace<E: core::fmt::Debug>(error: host_aurorafs::namespace::NamespaceError<E>) -> super::vfs_ro::VfsError {
    match &error {
        host_aurorafs::namespace::NamespaceError::Path(host_aurorafs::namespace::PathError::Invalid) =>
            super::vfs_ro::VfsError::BadPath,
        host_aurorafs::namespace::NamespaceError::Path(host_aurorafs::namespace::PathError::TooLong) =>
            super::vfs_ro::VfsError::TooLong,
        _ => {
            crate::log_warn!("aurorafs: 命名空间拒绝 {:?}", error);
            super::vfs_ro::VfsError::Aurora
        }
    }
}

#[cfg(feature = "aurorafs-ro")]
fn map_store<E: core::fmt::Debug>(error: StoreError<E>) -> super::vfs_ro::VfsError {
    crate::log_warn!("aurorafs: 事务拒绝 {:?}", error);
    super::vfs_ro::VfsError::Aurora
}

#[cfg(feature = "aurorafs-ro")]
pub fn open(disk: &dyn Block, port: u8, path: &str) -> Result<AuroraOpened, super::vfs_ro::VfsError> {
    let store = aurora_store(disk)?;
    let selected = host_aurorafs::read_transaction(&store).map_err(map_store)?;
    let root_lba = selected.root.superblock.root_lba;
    let generation = selected.root.superblock.root_generation;
    let namespace = host_aurorafs::namespace::Namespace::mount(&store, root_lba, generation)
        .map_err(map_namespace)?;
    let Some((inode_lba, inode)) = namespace
        .lookup_at(path.as_bytes())
        .map_err(map_namespace)? else {
        return Err(super::vfs_ro::VfsError::NotFound);
    };
    let stat = AuroraEntry::from_inode(inode, inode_lba)?;
    if stat.is_dir {
        return Ok(AuroraOpened::Dir {
            state: AuroraDirState { port, root_lba, generation, inode_lba, skipped: 0, exhausted: false, revision: 0 },
            stat,
        });
    }
    let mut bytes = [0u8; host_aurorafs::SLOT_BYTES];
    store.read_data(inode.data_lba, &mut bytes)
        .map_err(|_| super::vfs_ro::VfsError::Aurora)?;
    let header = host_aurorafs::data::decode_header(&bytes)
        .map_err(|_| super::vfs_ro::VfsError::Aurora)?;
    if header.generation != generation || header.payload_bytes != stat.size {
        return Err(super::vfs_ro::VfsError::Aurora);
    }
    Ok(AuroraOpened::File {
        cursor: AuroraCursor {
            port,
            root_lba,
            generation,
            data_lba: inode.data_lba,
            size: stat.size,
            position: 0,
            verifier: host_aurorafs::data::PayloadVerifier::new(header),
            revision: 0,
        },
        stat,
    })
}

#[cfg(feature = "aurorafs-ro")]
impl AuroraCursor {
    fn check_root<'a>(&self, disk: &'a dyn Block) -> Result<BlockStore<'a>, super::vfs_ro::VfsError> {
        let store = aurora_store(disk)?;
        let selected = host_aurorafs::read_transaction(&store).map_err(map_store)?;
        if selected.root.superblock.root_lba != self.root_lba
            || selected.root.superblock.root_generation != self.generation
        {
            return Err(super::vfs_ro::VfsError::Aurora);
        }
        Ok(store)
    }

    fn check_header(&self, store: &BlockStore<'_>) -> Result<(), super::vfs_ro::VfsError> {
        let mut bytes = [0u8; host_aurorafs::SLOT_BYTES];
        store.read_data(self.data_lba, &mut bytes)
            .map_err(|_| super::vfs_ro::VfsError::Aurora)?;
        let header = host_aurorafs::data::decode_header(&bytes)
            .map_err(|_| super::vfs_ro::VfsError::Aurora)?;
        if header != self.verifier.header() {
            return Err(super::vfs_ro::VfsError::Aurora);
        }
        Ok(())
    }

    pub fn read_chunk(&mut self, disk: &dyn Block, dst: &mut [u8]) -> Result<usize, super::vfs_ro::VfsError> {
        if dst.is_empty() || self.position as usize >= self.size as usize {
            return Ok(0);
        }
        let store = self.check_root(disk)?;
        self.check_header(&store)?;
        let want = dst.len().min(self.size as usize - self.position as usize);
        let sector_index = self.position as u64 / SECTOR_BYTES as u64;
        let in_sector = self.position as usize % SECTOR_BYTES;
        let payload_lba = self.data_lba.checked_add(1)
            .and_then(|lba| lba.checked_add(sector_index))
            .ok_or(super::vfs_ro::VfsError::Aurora)?;
        let mut sector = [0u8; SECTOR_BYTES];
        store.read_data(payload_lba, &mut sector)
            .map_err(|_| super::vfs_ro::VfsError::Aurora)?;
        let n = want.min(SECTOR_BYTES - in_sector);
        let next = self.position + n as u32;
        let consume_end = if next as usize == self.size as usize { SECTOR_BYTES } else { in_sector + n };
        let mut verifier = self.verifier;
        verifier.update(&sector[in_sector..consume_end])
            .map_err(|_| super::vfs_ro::VfsError::Aurora)?;
        if next as usize == self.size as usize {
            verifier.finish().map_err(|_| super::vfs_ro::VfsError::Aurora)?;
        }
        dst[..n].copy_from_slice(&sector[in_sector..in_sector + n]);
        self.verifier = verifier;
        self.position = next;
        Ok(n)
    }

    pub fn seek(&mut self, disk: &dyn Block, newpos: u32) -> Result<u32, super::vfs_ro::VfsError> {
        if newpos > self.size {
            return Err(super::vfs_ro::VfsError::BadOffset);
        }
        if newpos == self.position {
            return Ok(newpos);
        }
        let store = self.check_root(disk)?;
        self.check_header(&store)?;
        let mut candidate = *self;
        candidate.position = 0;
        candidate.verifier = host_aurorafs::data::PayloadVerifier::new(candidate.verifier.header());
        let mut scratch = [0u8; SECTOR_BYTES];
        while candidate.position < newpos {
            let want = (newpos - candidate.position) as usize;
            let n = candidate.read_chunk(disk, &mut scratch[..want.min(SECTOR_BYTES)])?;
            if n == 0 {
                return Err(super::vfs_ro::VfsError::Aurora);
            }
        }
        *self = candidate;
        Ok(newpos)
    }
}

#[cfg(feature = "aurorafs-ro")]
impl AuroraDirState {
    pub fn advance(&mut self, disk: &dyn Block) -> Result<Option<AuroraEntry>, super::vfs_ro::VfsError> {
        if self.exhausted {
            return Ok(None);
        }
        let store = aurora_store(disk)?;
        let selected = host_aurorafs::read_transaction(&store).map_err(map_store)?;
        if selected.root.superblock.root_lba != self.root_lba
            || selected.root.superblock.root_generation != self.generation
        {
            return Err(super::vfs_ro::VfsError::Aurora);
        }
        let namespace = host_aurorafs::namespace::Namespace::mount(&store, self.root_lba, self.generation)
            .map_err(map_namespace)?;
        let mut directory = [0u8; host_aurorafs::namespace::PATH_FIELD_BYTES];
        let mut directory_len = 0usize;
        let mut directory_found = false;
        namespace.scan_with_lba(|lba, inode| {
            if lba != self.inode_lba {
                return true;
            }
            directory.copy_from_slice(&inode.path);
            directory_len = inode.path_len as usize;
            directory_found = inode.kind == host_aurorafs::namespace::EntryKind::Dir
                && host_aurorafs::namespace::validate_path(&directory[..directory_len]).is_ok();
            !directory_found
        }).map_err(map_namespace)?;
        if !directory_found {
            return Err(super::vfs_ro::VfsError::Aurora);
        }
        let mut seen = 0u32;
        let mut found = None;
        namespace.scan_with_lba(|lba, inode| {
            let path = &inode.path[..inode.path_len as usize];
            let direct_child = if directory_len == 1 && directory[0] == b'/' {
                path.len() > 1 && !path[1..].contains(&b'/')
            } else {
                path.len() > directory_len + 1
                    && path.starts_with(&directory[..directory_len])
                    && path[directory_len] == b'/'
                    && !path[directory_len + 1..].contains(&b'/')
            };
            if !direct_child {
                return true;
            }
            if seen < self.skipped {
                seen += 1;
                return true;
            }
            seen += 1;
            found = Some((lba, *inode));
            false
        }).map_err(map_namespace)?;
        let Some((lba, inode)) = found else {
            self.exhausted = true;
            return Ok(None);
        };
        self.skipped += 1;
        AuroraEntry::from_inode(inode, lba).map(Some)
    }
}
