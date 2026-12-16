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
    /// **ADR-432**：true ⇒ 读走 `disk.read_sectors`（**绕过页缓存**）。
    ///
    /// 只给「两份盘上字节必须可比」的路径用：scrub、副本一致性，
    /// 以及任何「刚写完立刻读回比对」。
    ///
    /// **为什么用标志而不是两个类型**：`BlockStore` 被 `host_aurorafs` 的泛型
    /// 接口吃进去（`BlockData`/`Store`/`RecordStore`），换类型要改三层泛型。
    bypass_cache: bool,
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
        Ok(Self { disk, slot_a, slot_b, record_a, record_b, bypass_cache: false })
    }

    /// **ADR-432**：返回一个**同源、绕过缓存**的副本。
    ///
    /// 原 store 不变（判据 B4）—— 调用方用返回值，
    /// 而不是去改共享的那一份。
    pub const fn direct(&self) -> Self {
        Self {
            disk: self.disk,
            slot_a: self.slot_a,
            slot_b: self.slot_b,
            record_a: self.record_a,
            record_b: self.record_b,
            bypass_cache: true,
        }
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
        // **ADR-431：写后必须失效缓存。**
        //
        // 本片只给 `BlockData` 加了失效，而元数据走的是
        // `Store::write_slot` / `RecordStore::write_record_slot` —— 它们也写同一块盘。
        // 漏一个就是「写完读到旧数据」：实测 `t_aurorafs_store` 的
        // 「对象」与「副本/scrub」两格就是这么红的。
        let result = self.disk.write_sectors(self.lba(slot), bytes);
        #[cfg(feature = "fs-ro")]
        crate::filesystem::vfs_ro::cache_invalidate();
        result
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
        // **ADR-431**：同 `write_slot`，写后失效。
        let result = self.disk.write_sectors(self.record_lba(slot), bytes);
        #[cfg(feature = "fs-ro")]
        crate::filesystem::vfs_ro::cache_invalidate();
        result
    }
}

impl BlockData for BlockStore<'_> {
    type Error = BlockError;

    fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.check_data_range(lba, bytes.len())?;
        // **ADR-432**：直读模式绕过缓存。
        //
        // 副本比较与 scrub 要求「两份盘上字节可比」，
        // 而缓存会把不同时刻的写混在一起。
        if self.bypass_cache {
            return self.disk.read_sectors(lba, bytes);
        }
        // **ADR-433：非直读路径走页缓存。**
        //
        // ADR-431 回退时这里被拆成了直接读盘，于是 `direct()` 与它
        // **两个分支行为相同** —— ADR-432 的判据因此无法区分（实测证不红）。
        //
        // 恢复这一分支后，「直读 vs 缓存」才真的可区分，
        // 而副本比较与 scrub 已经走 `direct()`（ADR-433），不会被缓存污染。
        //
        // 裸 `aurorafs` 档（链里 S6 那六行用的就是它）没有 `fs-ro`，也就没有缓存可绕，
        // 只能退回直读 —— 那正是 ADR-431 回退后的行为。
        #[cfg(not(feature = "fs-ro"))]
        return self.disk.read_sectors(lba, bytes);
        // **ADR-757**：卷键带盘身份——`slot_a` 是格式常量，会让不同盘在缓存里串。
        #[cfg(feature = "fs-ro")]
        {
            let vol = crate::filesystem::vfs_ro::aurora_cache_vol(self.disk);
            for (index, chunk) in bytes.chunks_mut(SECTOR_BYTES).enumerate() {
                let mut sector = [0u8; SECTOR_BYTES];
                crate::filesystem::vfs_ro::cached_read(self.disk, vol, lba + index as u64, &mut sector)
                    .map_err(Self::Error::from)?;
                chunk.copy_from_slice(&sector[..chunk.len()]);
            }
            Ok(())
        }
    }

    fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Self::Error> {
        self.check_data_range(lba, bytes.len())?;
        // **ADR-431：写完必须让缓存失效。**
        //
        // 否则「写完立刻读」会拿到旧数据 —— 那是缓存引入的**新**危险，
        // 不是原有行为。判据 W1 专门验它。
        let result = self.disk.write_sectors(lba, bytes);
        #[cfg(feature = "fs-ro")]
        crate::filesystem::vfs_ro::cache_invalidate();
        result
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
    // **ADR-433：走直读。**
    //
    // 这四个函数都要求「两份盘上字节可比」：主份与副本逐字节对账、
    // scrub 要判断哪一份坏。**页缓存会把不同时刻的写混在一起**，
    // 于是「两份不一致」可能是缓存造成的假象。
    //
    // **这不依赖缓存分支是否存在** —— 现在直接读盘也对，
    // 以后接了缓存也对。那正是 ADR-432 §6.3 说的顺序。
    let direct = store.direct();
    host_aurorafs::read_data_object(&direct, root_lba, generation, payload)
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
    // **ADR-433：走直读。**
    //
    // 这四个函数都要求「两份盘上字节可比」：主份与副本逐字节对账、
    // scrub 要判断哪一份坏。**页缓存会把不同时刻的写混在一起**，
    // 于是「两份不一致」可能是缓存造成的假象。
    //
    // **这不依赖缓存分支是否存在** —— 现在直接读盘也对，
    // 以后接了缓存也对。那正是 ADR-432 §6.3 说的顺序。
    let direct = store.direct();
    host_aurorafs::read_replicated_data_object(
        &direct, root_lba, generation, primary_payload, replica_payload,
    )
}

pub fn scrub_replicated_data_object(
    store: &BlockStore<'_>,
    root_lba: u64,
    generation: u64,
    primary_payload: &mut [u8],
    replica_payload: &mut [u8],
) -> Result<host_aurorafs::ScrubResult, StoreError<BlockError>> {
    // **ADR-433：走直读。**
    //
    // 这四个函数都要求「两份盘上字节可比」：主份与副本逐字节对账、
    // scrub 要判断哪一份坏。**页缓存会把不同时刻的写混在一起**，
    // 于是「两份不一致」可能是缓存造成的假象。
    //
    // **这不依赖缓存分支是否存在** —— 现在直接读盘也对，
    // 以后接了缓存也对。那正是 ADR-432 §6.3 说的顺序。
    let direct = store.direct();
    host_aurorafs::scrub_replicated_data_object(
        &direct, root_lba, generation, primary_payload, replica_payload,
    )
}

const _: () = assert!(host_aurorafs::SLOT_BYTES == SECTOR_BYTES);
const _: () = assert!(host_aurorafs::alloc::RECORD_BYTES <= SECTOR_BYTES);

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
pub const PORT: u8 = 2;
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
/// 分配器管理的块数。与 ktests 里用的 128 一致（ADR-289）。
const ALLOC_BLOCKS: usize = 128;
const SLOT_A: u64 = 0;
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
const SLOT_B: u64 = 1;
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
const RECORD_A: u64 = 2;
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
const RECORD_B: u64 = 3;

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuroraEntry {
    pub path: [u8; host_aurorafs::namespace::PATH_FIELD_BYTES],
    pub path_len: u16,
    pub size: u32,
    pub is_dir: bool,
    pub inode_lba: u64,
}

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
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

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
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

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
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

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
#[derive(Debug, Clone, Copy)]
pub enum AuroraOpened {
    File { cursor: AuroraCursor, stat: AuroraEntry },
    Dir { state: AuroraDirState, stat: AuroraEntry },
}

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
fn aurora_store(disk: &dyn Block) -> Result<BlockStore<'_>, super::vfs_ro::VfsError> {
    BlockStore::new(disk, SLOT_A, SLOT_B, RECORD_A, RECORD_B)
        .map_err(|_| super::vfs_ro::VfsError::Aurora)
}

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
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

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
fn map_store<E: core::fmt::Debug>(error: StoreError<E>) -> super::vfs_ro::VfsError {
    crate::log_warn!("aurorafs: 事务拒绝 {:?}", error);
    super::vfs_ro::VfsError::Aurora
}

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
pub fn open(disk: &dyn Block, port: u8, path: &str) -> Result<AuroraOpened, super::vfs_ro::VfsError> {
    let store = match aurora_store(disk) {
        Ok(s) => s,
        Err(e) => {
            crate::log_info!("aurorafs-open: BlockStore 构造失败 path={} err={:?}", path, e);
            return Err(e);
        }
    };
    let selected = match host_aurorafs::read_transaction(&store) {
        Ok(s) => s,
        Err(e) => {
            crate::log_info!("aurorafs-open: read_transaction 失败 path={} err={:?}", path, e);
            return Err(map_store(e));
        }
    };
    let root_lba = selected.root.superblock.root_lba;
    let generation = selected.root.superblock.root_generation;
    let namespace = match host_aurorafs::namespace::Namespace::mount(&store, root_lba, generation) {
        Ok(n) => n,
        Err(e) => {
            crate::log_info!(
                "aurorafs-open: mount 失败 path={} root_lba={} gen={} slot={:?} sb_gen={} err={:?}",
                path, root_lba, generation, selected.root.slot,
                selected.root.superblock.generation, e
            );
            return Err(map_namespace(e));
        }
    };
    let Some((inode_lba, inode)) = namespace
        .lookup_at(path.as_bytes())
        .map_err(|e| { crate::log_info!("aurorafs-open: lookup 失败 path={} err={:?}", path, e); map_namespace(e) })? else {
        crate::log_info!("aurorafs-open: 条目不存在 path={}", path);
        return Err(super::vfs_ro::VfsError::NotFound);
    };
    let stat = match AuroraEntry::from_inode(inode, inode_lba) {
        Ok(s) => s,
        Err(e) => {
            crate::log_info!("aurorafs-open: from_inode 失败 path={} err={:?}", path, e);
            return Err(e);
        }
    };
    if stat.is_dir {
        return Ok(AuroraOpened::Dir {
            state: AuroraDirState { port, root_lba, generation, inode_lba, skipped: 0, exhausted: false, revision: 0 },
            stat,
        });
    }
    let mut bytes = [0u8; host_aurorafs::SLOT_BYTES];
    store.read_data(inode.data_lba, &mut bytes)
        .map_err(|_| super::vfs_ro::VfsError::Aurora)?;
    let header = match host_aurorafs::data::decode_header(&bytes) {
        Ok(h) => h,
        Err(e) => {
            crate::log_info!("aurorafs-open: 数据头解码失败 path={} lba={} err={:?}", path, inode.data_lba, e);
            return Err(super::vfs_ro::VfsError::Aurora);
        }
    };
    if header.generation != generation || header.payload_bytes != stat.size {
        crate::log_info!(
            "aurorafs-open: 世代/大小不符 path={} hdr_gen={} root_gen={} hdr_bytes={} stat_size={}",
            path, header.generation, generation, header.payload_bytes, stat.size
        );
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

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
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

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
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

// ============================================================================
// ADR-326：写入的产品入口（把 `write::execute` 接到真盘）
// ============================================================================

/// 内核侧一次写入的结果。失败原因保留 `write::ExecError` 的**分类**，
/// 不并成一个 bool —— 「校验没过」与「发布失败」是完全不同的事故。
#[cfg(feature = "aurorafs-rw")]
pub enum WriteOutcome {
    Ok { data_lba: u64, inode_lba: u64 },
    /// 前置校验没过（**一个字节都没写**）
    Check(host_aurorafs::write::WriteError),
    /// 发布失败（allocator 或 superblock）
    Publish,
    /// 存储层错误
    Io(BlockError),
    /// 分配器耗尽
    NoSpace,
}

/// 把一份数据写进 AuroraFS，并发布新根。
///
/// **为什么这个函数要重读一次事务**：调用方可能持有旧的 `TransactionSelection`，
/// 而盘上的状态可能已经被别的写入推进过。重读一次保证「以盘为准」，
/// 也保证 `transaction_target` 的世代检查是在**当前真实状态**上做的。
#[cfg(feature = "aurorafs-rw")]
pub fn write_file(disk: &dyn Block, path: &str, data: &[u8]) -> WriteOutcome {
    write_file_ex(disk, path, data, 0)
}

/// 带 `expect_inode` 的写入口（2026-12-04 加）：`0` = 新建，非 0 = 覆盖已有对象。
///
/// 为什么要这个：`close` 的提交必须能**覆盖** open 时建好的占位条目。
/// 旧 `write_file` 固定写 `expect_inode: 0`（新建），于是提交撞 `AlreadyExists` ——
/// 实测 `run-21624/21625`：`aurora-write: 提交失败 slot=0 字节=100 原因=校验`。
/// 覆盖时传的是**目标当前的 `data_lba`**（`InodeRecord` 没有独立 id，它的身份就是
/// 指向的数据块 —— 见 `host-aurorafs/src/write.rs:35-38`），不是随便一个非零值。
#[cfg(feature = "aurorafs-rw")]
pub fn write_file_ex(
    disk: &dyn Block,
    path: &str,
    data: &[u8],
    expect_inode: u64,
) -> WriteOutcome {
    let store = match aurora_store(disk) {
        Ok(s) => s,
        Err(_) => {
            crate::log_info!("aurorafs-write: BlockStore 构造失败");
            return WriteOutcome::Io(BlockError::Refused);
        }
    };
    let mut txn = match host_aurorafs::read_transaction(&store) {
        Ok(t) => t,
        Err(_) => {
            crate::log_info!("aurorafs-write: read_transaction 失败");
            return WriteOutcome::Publish;
        }
    };
    // **`root_lba` 是根清单扇区，不是 B 树根。**
    //
    // `superblock.root_lba`（本机 = 4）指向 `RootManifest` 扇区；
    // 真正的 B 树根在 `manifest.btree_root_lba`（本机 = 66）。
    // 第一版把 `root_lba` 当 B 树根喂给 `BTree::open`，QEMU 里报 `BTreeInsert(格式)` ——
    // 因为那 512 字节是 manifest 不是树节点。
    //
    // 本片**只读不写 manifest**：写入路径要同时更新 manifest 与 superblock，
    // 那是 ADR-326 §未决 的内容。所以这里先读 manifest 拿到树根，插入后**不发布**。
    // **manifest 在 `root_lba + 1`，不是 `root_lba`。**
    //
    // 布局是「数据头 + 清单」两扇区：`root_lba` 是 `AURORAD` 数据头（带 CRC 与长度），
    // `root_lba + 1` 才是 `AURORAN` 清单。
    // 权威依据：`tools/aurorafs_image_verify.py:91-92` ——
    //   root_header = decode_data_header(sector(root_lba))
    //   manifest    = decode_manifest(sector(root_lba + 1))
    //
    // 第一版直接读 `root_lba` 当 manifest，报 `Magic` —— 差了一个扇区。
    let manifest_lba = txn.root.superblock.root_lba + 1;
    let manifest = {
        let store = match aurora_store(disk) {
            Ok(s) => s,
            Err(_) => return WriteOutcome::Io(BlockError::Refused),
        };
        let mut bytes = [0u8; host_aurorafs::SLOT_BYTES];
        if store.read_data(manifest_lba, &mut bytes).is_err() {
            crate::log_info!("aurorafs-write: 读 manifest 失败 lba={}", manifest_lba);
            return WriteOutcome::Publish;
        }
        match host_aurorafs::namespace::decode_manifest(&bytes) {
            Ok(m) => m,
            Err(e) => {
                crate::log_info!("aurorafs-write: manifest 解码失败 {:?} lba={}", e, manifest_lba);
                return WriteOutcome::Publish;
            }
        }
    };
    let mut root = manifest.btree_root_lba;

    // 分配器从盘上的记录恢复 —— **不是新建一个空的**。
    // 新建空分配器会让「已用块」全部变回空闲，那是 ADR-324 那个缺陷的另一副面孔。
    let mut allocator = CowNodeAllocator::<ALLOC_BLOCKS>::new();
    if allocator.restore_record(txn.allocator).is_err() {
        crate::log_info!("aurorafs-write: 分配器恢复失败 used={} gen={}", txn.allocator.used, txn.allocator.generation);
        return WriteOutcome::Publish;
    }
    crate::log_info!("aurorafs-write: 分配器已恢复 used={} 空闲={}", allocator.used(), ALLOC_BLOCKS as u32 - allocator.used());

    // 查询回调：用盘上的命名空间回答「这个路径现在是什么」。
    // 它必须能回答**父目录**（`/a`）与**目标本身**（`/a/x`）两种问法。
    //
    // **先把要用到的值取出来**：闭包借用 `root` 与 `txn`，而后面还要可变借用它们，
    // 直接捕获会撞 `E0502`（第一次编译就是这么红的）。
    let txn_generation = txn.root.superblock.generation;
    // **`Namespace::mount` 要的是 B 树根（=66），不是 manifest 的 LBA（=4）。**
    // **`Namespace::mount` 要的是根清单的数据头 LBA（`superblock.root_lba`），不是 B 树根。**
    //
    // 它自己会读 `root_lba`（AURORAD 数据头）→ `root_lba+1`（AURORAN 清单）→ `manifest.btree_root_lba`（树）。
    // 传 B 树根进去会报 `Data(Magic)` —— 那里是树节点不是数据头。这是「根有四种含义」的第四次咬人。
    let lookup_root = txn.root.superblock.root_lba;
    let lookup_generation = txn.root.superblock.root_generation;
    let lookup = |p: &[u8]| -> Option<host_aurorafs::namespace::InodeRecord> {
        let ns = match host_aurorafs::namespace::Namespace::mount(&store, lookup_root, lookup_generation) {
            Ok(n) => n,
            Err(e) => {
                crate::log_info!("aurorafs-write: mount 失败 root={} gen={} {:?}", lookup_root, lookup_generation, e);
                return None;
            }
        };
        match ns.lookup(p) {
            Ok(v) => {
                crate::log_info!("aurorafs-write: lookup {:?} ⇒ {:?}", p, v.map(|i| i.kind));
                v
            }
            Err(e) => {
                crate::log_info!("aurorafs-write: lookup {:?} 出错 {:?}", p, e);
                None
            }
        }
    };

    // 执行者每次分配后会用 `NodeAllocator::record()` 重新取快照（ADR-326 加的默认方法），
    // 所以这里传进去的那份只是「起始状态」；真正发布的是分配完之后的那份。
    let record_after = host_aurorafs::btree::NodeAllocator::record(&allocator).unwrap_or(txn.allocator);

    let req = host_aurorafs::write::WriteRequest { path: path.as_bytes(), data, expect_inode };
    let result = host_aurorafs::write::execute(
        &store,
        &mut allocator,
        &mut root,
        &mut txn,
        &req,
        lookup,
        txn_generation,
        record_after,
    );
    if let Err(ref e) = result {
        crate::log_info!("aurorafs-write: execute 失败 {:?}", e);
    }
    match result {
        Ok(done) => WriteOutcome::Ok { data_lba: done.data_lba, inode_lba: done.inode_lba },
        Err(host_aurorafs::write::ExecError::Check(e)) => {
            crate::log_info!("aurorafs-write: 校验失败 {:?}", e);
            WriteOutcome::Check(e)
        }
        Err(host_aurorafs::write::ExecError::Store(_)) => WriteOutcome::Io(BlockError::Refused),
        Err(e @ (host_aurorafs::write::ExecError::AllocData
                | host_aurorafs::write::ExecError::AllocInode)) => {
            crate::log_info!("aurorafs-write: 分配失败 {:?}", e);
            WriteOutcome::NoSpace
        }
        Err(host_aurorafs::write::ExecError::BTreeOpen) => {
            crate::log_info!("aurorafs-write: B 树打开失败");
            WriteOutcome::Publish
        }
        Err(host_aurorafs::write::ExecError::BTreeInsert(kind)) => {
            crate::log_info!("aurorafs-write: B 树插入失败 分类={}", kind);
            WriteOutcome::Publish
        }
        Err(e @ (host_aurorafs::write::ExecError::AllocManifest
                | host_aurorafs::write::ExecError::ManifestWrite)) => {
            crate::log_info!("aurorafs-write: manifest 失败 {:?}", e);
            WriteOutcome::Publish
        }
        Err(host_aurorafs::write::ExecError::Publish) => {
            crate::log_info!("aurorafs-write: 发布失败（未分类）");
            WriteOutcome::Publish
        }
        Err(host_aurorafs::write::ExecError::PublishDetail(kind)) => {
            crate::log_info!("aurorafs-write: 发布失败 分类={}", kind);
            WriteOutcome::Publish
        }
        Err(e) => {
            crate::log_info!("aurorafs-write: 未归类错误 {:?}", e);
            WriteOutcome::Publish
        }
    }
}

// ============================================================================
// ADR-326：把 `CowAllocator` 接成 `NodeAllocator`
// ============================================================================

/// `CowAllocator<BLOCKS>` 的 `allocate(count)` 要块数，而 `NodeAllocator::allocate()`
/// 一次只问一块。这层适配把两者接上，并让 `record()` 返回**当前**快照 ——
/// 那是发布时要用的那份（执行者内部会重新取）。
#[cfg(feature = "aurorafs-rw")]
pub struct CowNodeAllocator<const BLOCKS: usize> {
    inner: host_aurorafs::alloc::CowAllocator<BLOCKS>,
}

#[cfg(feature = "aurorafs-rw")]
impl<const BLOCKS: usize> CowNodeAllocator<BLOCKS> {
    pub fn new() -> Self {
        Self { inner: host_aurorafs::alloc::CowAllocator::new() }
    }

    pub fn restore_record(
        &mut self,
        record: host_aurorafs::alloc::AllocatorRecord,
    ) -> Result<(), host_aurorafs::alloc::AllocError> {
        self.inner.restore_record(record)
    }

    pub fn used(&self) -> u32 {
        self.inner.used()
    }
}

#[cfg(feature = "aurorafs-rw")]
impl<const BLOCKS: usize> host_aurorafs::btree::NodeAllocator for CowNodeAllocator<BLOCKS> {
    type Error = ();

    fn allocate(&mut self) -> Result<u64, ()> {
        // 逐次打日志：ADR-327 里世代停在 8，需要看清每次分配到底有没有推进。
        let before_gen = self.inner.generation();
        let before_active = self.inner.active();
        match self.inner.allocate(1) {
            Ok(allocation) => {
                crate::log_info!(
                    "aurorafs-alloc: ok start={} gen {}→{} active {:?}→{:?} used={}",
                    allocation.start, before_gen, allocation.generation, before_active,
                    allocation.slot, self.inner.used()
                );
                Ok(u64::from(allocation.start))
            }
            Err(e) => {
                crate::log_info!("aurorafs-alloc: 失败 {:?} gen={} active={:?}", e, before_gen, before_active);
                Err(())
            }
        }
    }

    /// **一次拿一段连续块**（2026-12-04）：直接转给 `CowAllocator::allocate(count)`。
    ///
    /// 不覆写这个默认实现会退化成「循环调单块 allocate」，而 `CowAllocator` 每调一次
    /// 换一次边 ⇒ 段长为偶数时回到原槽 ⇒ 发布报「记录槽未换边」。
    fn allocate_run(&mut self, count: u64) -> Result<u64, ()> {
        let ucount = match u32::try_from(count) {
            Ok(v) => v,
            Err(_) => return Err(()),
        };
        let before_gen = self.inner.generation();
        match self.inner.allocate(ucount) {
            Ok(allocation) => {
                crate::log_info!(
                    "aurorafs-alloc-run: ok start={} count={} gen {}",
                    allocation.start, count, before_gen
                );
                Ok(u64::from(allocation.start))
            }
            Err(e) => {
                crate::log_info!("aurorafs-alloc-run: fail {:?} count={}", e, count);
                Err(())
            }
        }
    }

    fn record(&self) -> Option<host_aurorafs::alloc::AllocatorRecord> {
        Some(self.inner.record())
    }

    fn record_for_publish(&self) -> Option<host_aurorafs::alloc::AllocatorRecord> {
        Some(self.inner.record_for_publish())
    }
}

/// ADR-326：在真盘上跑一次完整写入 —— 写、重启式重读、查回。
///
/// 这是 `write::execute` 第一次在 QEMU 里跑。之前它只在宿主测试里跑过。
#[cfg(feature = "aurorafs-rw")]
pub fn t_aurorafs_write_product() -> bool {
    // 引导盘就是 `PORT` 那块 —— 与 `fs_open` 的 `DISK` 同一个常量。
    let disk = crate::filesystem::vfs::AhciDisk { port: PORT };
    // 先读一次当前状态，记下起始根与 used
    let before = {
        let store = match aurora_store(&disk) {
            Ok(s) => s,
            Err(_) => {
                crate::log_info!("aurorafs-write: 挂载失败 ⇒ false");
                return false;
            }
        };
        host_aurorafs::read_transaction(&store).ok()
    };
    let Some(before) = before else {
        crate::log_info!("aurorafs-write: 读事务失败 ⇒ false");
        return false;
    };
    let used_before = before.allocator.used;

    // 写一条固定的测试数据
    // **用一个镜像里不存在的路径**：`/AURORA.TXT` 是 mkfs 预置的，
    // 用 `expect_inode: 0`（新建）去写它会撞 `AlreadyExists` —— 第一次跑就是这里红的。
    let payload = b"aurora-rw-probe";
    let outcome = write_file(&disk, "/RWPROBE.TXT", payload);
    let (data_lba, inode_lba) = match outcome {
        WriteOutcome::Ok { data_lba, inode_lba } => (data_lba, inode_lba),
        other => {
            crate::log_info!("aurorafs-write: 写入失败 {:?} ⇒ false", match other {
                WriteOutcome::Check(_) => "校验",
                WriteOutcome::Publish => "发布",
                WriteOutcome::Io(_) => "IO",
                WriteOutcome::NoSpace => "无空间",
                WriteOutcome::Ok { .. } => "?",
            });
            return false;
        }
    };

    // 「重启」：完全从盘上重读，不碰内存里的任何状态
    let after = {
        let store = match aurora_store(&disk) {
            Ok(s) => s,
            Err(_) => return false,
        };
        host_aurorafs::read_transaction(&store).ok()
    };
    let Some(after) = after else {
        crate::log_info!("aurorafs-write: 重启后读事务失败 ⇒ false");
        return false;
    };

    // 判据：①分配器 used 必须增长 ②root 世代前进 ③条目必须查得回
    let used_grew = after.allocator.used > used_before;
    let generation_advanced = after.root.superblock.generation > before.root.superblock.generation;
    let readable = {
        let store = match aurora_store(&disk) {
            Ok(s) => s,
            Err(_) => return false,
        };
        match host_aurorafs::namespace::Namespace::mount(
            &store,
            after.root.superblock.root_lba,
            after.root.superblock.root_generation,
        ) {
            Ok(ns) => ns.lookup_at(b"/RWPROBE.TXT").ok().flatten().is_some_and(|(lba, _)| lba == inode_lba),
            Err(_) => false,
        }
    };
    // **判据分两层，日志里必须分开写**：
    let write_ok = used_grew && generation_advanced;
    let ok = write_ok && readable;
    crate::log_info!(
        "aurorafs-write: data_lba={} inode_lba={} used={}→{} 世代={}→{} 写入={} 可读={} ⇒ {}",
        data_lba, inode_lba, used_before, after.allocator.used,
        before.root.superblock.generation, after.root.superblock.generation, write_ok, readable, ok
    );
    ok
}
/// ADR-329：**产品路径**的写 —— 走 `open_node_product(..., OPEN_WRITE)`。
///
/// 与 `t_aurorafs_write_product` 的区别：那条直接调 `write_file`，
/// 这条走**用户态真正会走的那条路**（`fs_open` 的挂载表解析 + 写分支）。
///
/// **用例必须自足**（AGENTS.md）：`.ktests` 的顺序由链接器决定，不能假设别的用例已经写过盘。
/// 第一版就是靠「另一个用例碰巧先跑过」才显得能过，实际先跑时报 `产品写=false`。
#[cfg(feature = "aurorafs-rw")]
pub fn t_aurorafs_product_write() -> bool {
    // ① 挂载点必须可写（ADR-329 改了 MOUNTS）
    let writable = crate::filesystem::fs_open::MOUNTS
        .iter()
        .any(|m| m.prefix == "/aurora" && m.writable);
    // ② 产品路径的写必须成功（用一个**本用例独有**的路径，避免与别的用例抢名）
    let opened = crate::filesystem::fs_open::open_node_product(
        "/aurora/PRODWR.TXT",
        crate::filesystem::fs_open::OPEN_WRITE,
    )
    .is_ok();
    // ③ 写完之后按只读打开必须查得到（否则「写成功」是假的）
    let readable = crate::filesystem::fs_open::open_node_product(
        "/aurora/PRODWR.TXT",
        crate::filesystem::fs_open::OPEN_READ_ONLY,
    )
    .is_ok();
    let ok = writable && opened && readable;
    crate::log_info!(
        "aurorafs-prodwrite: 挂载可写={} 产品写={} 写后可读={} ⇒ {}",
        writable, opened, readable, ok
    );
    ok
}

/// **ADR-403**：提交用的静态操作区（64 KiB）。
///
/// 为什么不在栈上：AGENTS 硬约束「栈数组不许跟容量走」。
/// 为什么不是 1 MiB：那会是常驻 1 MiB，而槽链的上限就是 64 KiB。
#[cfg(feature = "aurorafs-rw")]
fn commit_scratch() -> &'static mut [u8] {
        static mut BUF: [u8; super::aurorafs_writebuf::MAX_CHAIN_SLOTS * super::aurorafs_writebuf::BUF_BYTES] =
        [0u8; super::aurorafs_writebuf::MAX_CHAIN_SLOTS * super::aurorafs_writebuf::BUF_BYTES];
    // SAFETY: 单核提交路径；调用方（`commit_write_buffer`）在 `close` 里且不并发。
    unsafe { &mut *core::ptr::addr_of_mut!(BUF) }
}

/// ADR-336：把写缓冲里的数据整份提交进 AuroraFS。
///
/// **为什么放在这里而不是 `capability/handle.rs`**：提交要调 `write_file`（storage 侧），
/// 放在 `handle.rs` 会新增 17 个 `capability->storage` 引用站点（ADR-044 棘轮）。
/// 移到这里之后 `handle.rs` 只调这一个函数 —— 一条边。
///
/// **失败不重试、不静默**：数据已经取出来了，失败就释放槽并记日志 ——
/// 调用方（`close`）拿不到返回值，静默重试只会让问题更难查。
#[cfg(feature = "aurorafs-rw")]
pub fn commit_write_buffer_ex(wslot: u8, release: bool) {
    use super::aurorafs_writebuf;
    // **ADR-403**：提交缓冲必须能装下**整条链**。
    //
    // 第一版这里是 `[0u8; BUF_BYTES]`（4096），而槽链可以积到 65536。
    // 实测后果：`append` 接受了 5000 字节（判据看着绿），
    // 但提交时 `peek` 越界报 `TooLarge`，**盘上还是上一次的 200 字节** ——
    // 那是「写成功了但没落盘」，比原来更坏。
    let mut path = [0u8; aurorafs_writebuf::PATH_BYTES];
    let buf = commit_scratch();
    let (len, path_len) = match aurorafs_writebuf::peek(wslot, &mut buf[..], &mut path) {
        Ok(v) => v,
        Err(aurorafs_writebuf::BufError::Empty) => {
            // 打开后一个字节都没写：合法；close 时释放，fsync 时保留槽。
            if release { let _ = aurorafs_writebuf::release(wslot); }
            return;
        }
        Err(e) => {
            crate::log_warn!("aurora-write: peek 失败 {:?} slot={}", e, wslot);
            if release { let _ = aurorafs_writebuf::release(wslot); }
            return;
        }
    };
    let disk = crate::filesystem::vfs::AhciDisk { port: PORT };
    let path_str = core::str::from_utf8(&path[..path_len]).unwrap_or("");
    // **覆盖语义（2026-12-04 修）**：`close` 提交的是覆盖，不是新建。
    //
    // `fs_open` 的写分支在 open 时已经建了占位条目，所以提交必然撞 `AlreadyExists`。
    // 这里先查一次目标当前的 `data_lba` 当 `expect_inode`（`InodeRecord` 没有独立 id，
    // 身份就是它指向的数据块），查不到（例如条目被删了）才退回新建。
    //
    // 为什么不用 `AuroraCursor::data_lba`：`commit_write_buffer` 只拿得到槽号，
    // 句柄早就不在手上了（票是临时的）。重查一次是这里唯一自足的做法。
    let expect_inode = match crate::filesystem::aurorafs::open(&disk, PORT, path_str) {
        Ok(crate::filesystem::aurorafs::AuroraOpened::File { cursor, .. }) => cursor.data_lba,
        _ => 0,
    };
    let outcome = write_file_ex(&disk, path_str, &buf[..len], expect_inode);
    match outcome {
        WriteOutcome::Ok { data_lba, inode_lba } => crate::log_info!(
            "aurora-write: 提交成功 slot={} 字节={} data_lba={} inode_lba={}",
            wslot, len, data_lba, inode_lba
        ),
        other => crate::log_warn!(
            "aurora-write: 提交失败 slot={} 字节={} 原因={}",
            wslot, len,
            match other {
                WriteOutcome::Check(_) => "校验",
                WriteOutcome::Publish => "发布",
                WriteOutcome::Io(_) => "IO",
                WriteOutcome::NoSpace => "无空间",
                WriteOutcome::Ok { .. } => "?",
            }
        ),
    }
    if release { let _ = aurorafs_writebuf::release(wslot); }
}

/// ADR-752: fsync commits but keeps the write slot alive for later appends.
#[cfg(feature = "aurorafs-rw")]
pub fn fsync_write_buffer(wslot: u8) { commit_write_buffer_ex(wslot, false); }

/// ADR-336: close commits and releases the slot (legacy behavior).
#[cfg(feature = "aurorafs-rw")]
pub fn commit_write_buffer(wslot: u8) { commit_write_buffer_ex(wslot, true); }

/// ADR-336：为写句柄占一个缓冲槽（`handle::begin_write` 调）。
///
/// **为什么要这一层**：`handle` 若直接引用 `aurorafs_writebuf`，
/// 会同时产生 `capability->storage` 与 `storage->capability` 两条环内边（双向环）。
/// 收敛成这一个函数后，`handle` 只依赖 `aurorafs`，而 `writebuf` 是 `aurorafs` 的同模块邻居。
#[cfg(feature = "aurorafs-rw")]
pub fn open_write_buffer(path: &[u8]) -> Option<u8> {
    super::aurorafs_writebuf::open(path).ok()
}

/// ADR-336：把用户数据追加进写缓冲（`handle::write_chunk` 调）。
#[cfg(feature = "aurorafs-rw")]
pub fn append_write_buffer(slot: u8, src: &[u8]) -> Option<usize> {
    super::aurorafs_writebuf::append(slot, src).ok()
}

/// 写缓冲能容纳的路径上限（字节）。
///
/// **为什么要这个包装而不是让 `handle` 直接读 `writebuf::PATH_BYTES`**：
/// 那是 `capability -> storage` 的一条环内边，ADR-044 的棘轮只许减不许增。
/// 收敛成常量再导出，站点数就不变。
#[cfg(feature = "aurorafs-rw")]
pub const WRITE_BUFFER_PATH_BYTES: usize = super::aurorafs_writebuf::PATH_BYTES;

/// 释放一个写缓冲槽（`handle::begin_write` 在世代复核失败时调）。
///
/// 与 `open_write_buffer` 对称：同样是为了不新增 `capability -> storage` 环内边。
#[cfg(feature = "aurorafs-rw")]
pub fn release_write_buffer(slot: u8) {
    let _ = super::aurorafs_writebuf::release(slot);
}