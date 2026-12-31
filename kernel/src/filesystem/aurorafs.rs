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
#[cfg(feature = "aurorafs-rw")]
/// 分配器管理的块数。ADR-887：`AURORAAL` v2 32×u64 位图覆盖 LBA 0..2047（与 mkfs 镜像 2048 扇区一致）。
const ALLOC_BLOCKS: usize = host_aurorafs::alloc::BITMAP_BLOCKS;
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
    /// ADR-900：包安装写入的 inode mode（0=普通文件，1=可执行；目录恒 0）。
    pub mode: u32,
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
            mode: inode.mode,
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
    /// ADR-902：盘上命名空间条目枚举完后，继续枚举共享写缓存中的脏文件。
    pub disk_done: bool,
    pub pending_cursor: u8,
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

/// 直读 store（绕过页缓存）：写事务（持 `RANK_FS_TXN(2)`）避免触达 rank 1 门闩；`open` 读路径（含 ro）同样用它保证读到盘上最新字节（如「损坏原子」判据）。
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
fn aurora_store_rw(disk: &dyn Block) -> Result<BlockStore<'_>, super::vfs_ro::VfsError> {
    aurora_store(disk).map(|s| s.direct())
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
    let store = match aurora_store_rw(disk) {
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
    if path == "/" {
        let mut rp = [0u8; host_aurorafs::namespace::PATH_FIELD_BYTES];
        rp[0] = b'/';
        return Ok(AuroraOpened::Dir {
            state: AuroraDirState { port, root_lba, generation, inode_lba: u64::MAX, skipped: 0, exhausted: false, disk_done: false, pending_cursor: 0, revision: 0 },
            stat: AuroraEntry { path: rp, path_len: 1, size: 0, is_dir: true, inode_lba: u64::MAX, mode: 0 },
        });
    }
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
            state: AuroraDirState { port, root_lba, generation, inode_lba, skipped: 0, exhausted: false, disk_done: false, pending_cursor: 0, revision: 0 },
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
    if header.generation > generation || header.payload_bytes < stat.size {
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
        let header_payload = self.verifier.header().payload_bytes as usize;
        // ADR-886：单次调用跨扇区读满 `want`（原先一次只读一个扇区最多 512B，导致 ring3 读 ELF
        // 每 512B 就重做一次 superblock/root/header 校验）。verifier 与 position 用局部变量
        // 推进，全部成功后才写回，保证中途失败时不推进游标。
        let mut verifier = self.verifier;
        let mut sector = [0u8; SECTOR_BYTES];
        let mut done = 0usize;
        while done < want {
            let pos = self.position as usize + done;
            let sector_index = pos / SECTOR_BYTES;
            let in_sector = pos % SECTOR_BYTES;
            let payload_lba = self.data_lba.checked_add(1)
                .and_then(|lba| lba.checked_add(sector_index as u64))
                .ok_or(super::vfs_ro::VfsError::Aurora)?;
            store.read_data(payload_lba, &mut sector)
                .map_err(|_| super::vfs_ro::VfsError::Aurora)?;
            let n = (want - done).min(SECTOR_BYTES - in_sector);
            let next = pos + n;
            let full_tail = next == header_payload;
            let consume_end = if full_tail { SECTOR_BYTES } else { in_sector + n };
            verifier.update(&sector[in_sector..consume_end])
                .map_err(|_| super::vfs_ro::VfsError::Aurora)?;
            if full_tail {
                verifier.finish().map_err(|_| super::vfs_ro::VfsError::Aurora)?;
            }
            dst[done..done + n].copy_from_slice(&sector[in_sector..in_sector + n]);
            done += n;
        }
        self.verifier = verifier;
        self.position += done as u32;
        Ok(done)
    }

    pub fn seek(&mut self, disk: &dyn Block, newpos: u32) -> Result<u32, super::vfs_ro::VfsError> {
        // ADR-885 待落盘写缓存文件（root_lba/data_lba=0）没有盘上数据头可供重建校验；
        // 位置移动由调用方按 StatV1 size 校验，这里只更新游标（tar 读完归档后按块对齐 lseek）。
        if self.root_lba == 0 || self.data_lba == 0 {
            self.position = newpos;
            return Ok(newpos);
        }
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
        if self.inode_lba == u64::MAX {
            directory[0] = b'/';
            directory_len = 1;
            directory_found = true;
        } else {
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
        }
        if !directory_found {
            return Err(super::vfs_ro::VfsError::Aurora);
        }
        let direct_child = |path: &[u8]| {
            if directory_len == 1 && directory[0] == b'/' {
                path.len() > 1 && !path[1..].contains(&b'/')
            } else {
                path.len() > directory_len + 1
                    && path.starts_with(&directory[..directory_len])
                    && path[directory_len] == b'/'
                    && !path[directory_len + 1..].contains(&b'/')
            }
        };
        if !self.disk_done {
            let mut seen = 0u32;
            let mut found = None;
            namespace.scan_with_lba(|lba, inode| {
                let path = &inode.path[..inode.path_len as usize];
                if !direct_child(path) {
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
            if let Some((lba, inode)) = found {
                self.skipped += 1;
                return AuroraEntry::from_inode(inode, lba).map(Some);
            }
            self.disk_done = true;
            self.pending_cursor = 0;
        }
        // ADR-902：只有读写档有待落盘文件。只读档枚举完盘上条目后直接结束。
        #[cfg(feature = "aurorafs-rw")]
        while (self.pending_cursor as usize) < super::aurorafs_writebuf::MAX_WRITEBUF {
            let idx = self.pending_cursor as usize;
            self.pending_cursor = self.pending_cursor.saturating_add(1);
            let Some(p) = super::aurorafs_writebuf::pending_entry(self.port, idx) else { continue };
            let path = &p.path[..p.path_len];
            if !direct_child(path) {
                continue;
            }
            if namespace.lookup_at(path).ok().flatten().is_some() {
                continue;
            }
            let mut entry_path = [0u8; host_aurorafs::namespace::PATH_FIELD_BYTES];
            if p.path_len > entry_path.len() {
                continue;
            }
            entry_path[..p.path_len].copy_from_slice(path);
            return Ok(Some(AuroraEntry {
                path: entry_path,
                path_len: p.path_len as u16,
                size: p.size as u32,
                is_dir: false,
                inode_lba: 0,
                mode: 0,
            }));
        }
        self.exhausted = true;
        Ok(None)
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
    let store = match aurora_store_rw(disk) {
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
        let store = match aurora_store_rw(disk) {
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
        manifest.entry_count,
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
    let writable = crate::filesystem::fs_open::MOUNTS
        .iter()
        .any(|m| m.prefix == "/aurora" && m.writable);
    // ADR-885 ①：open(OPEN_WRITE) 不再写 1B 占位 —— 仅 open 不写时盘上不得出现新 inode。
    let opened = crate::filesystem::fs_open::open_node_product(
        "/aurora/PRODWR.TXT",
        crate::filesystem::fs_open::OPEN_WRITE,
    );
    let disk = crate::filesystem::vfs::AhciDisk { port: PORT };
    let on_disk_before_write = open(&disk, PORT, "/PRODWR.TXT").is_ok();
    let Some(node) = opened.ok() else { return false };
    let (cur, stat) = match node {
        crate::filesystem::fs_open::OpenedNode::AuroraFile { cursor, stat, .. } => (cursor, stat),
        _ => return false,
    };
    let ok_open = writable && !on_disk_before_write && stat.inode_lba == 0;
    // ADR-885 ②：写进共享缓存后**不 close 也不 fsync**，另一句柄读立刻可见；盘上仍未提交。
    let payload = b"aurora-p1-visible";
    let w = cache_file_write(PORT, &stat.path[..stat.path_len as usize], cur.position as usize, payload, &disk).is_ok();
    let mut back = [0u8; 32];
    let read_unflushed = cache_file_read(PORT, &stat.path[..stat.path_len as usize], 0, &mut back, &disk);
    let visible_now = matches!(read_unflushed, Ok(Some(n)) if n == payload.len()) && back[..payload.len()] == *payload;
    let still_not_on_disk = open(&disk, PORT, "/PRODWR.TXT").is_err();
    // ADR-885 ③：显式 fsync 后真正落盘，盘上直接按最新根查得到。
    let fsync_ok = fsync_cached_file(PORT, &stat.path[..stat.path_len as usize]);
    let readable_after_fsync = match open(&disk, PORT, "/PRODWR.TXT") {
        Ok(AuroraOpened::File { mut cursor, .. }) => {
            let mut rb = [0u8; 32];
            matches!(cursor.read_chunk(&disk, &mut rb), Ok(n) if n == payload.len()) && rb[..payload.len()] == *payload
        }
        _ => false,
    };
    let ok = ok_open && w && visible_now && still_not_on_disk && fsync_ok && readable_after_fsync;
    crate::log_info!(
        "aurorafs-prodwrite: 挂载可写={} 无占位open={} 写后可读未fsync={} 落盘前盘无项={} fsync={} fsync后盘读={} ⇒ {}",
        writable, ok_open, visible_now, still_not_on_disk, fsync_ok, readable_after_fsync, ok
    );
    ok
}

// ===================== ADR-885：共享写缓存与 fsync 落盘（RANK_FS_TXN = 2） =====================

#[cfg(feature = "aurorafs-rw")]
pub const WRITE_BUFFER_PATH_BYTES: usize = super::aurorafs_writebuf::PATH_BYTES;

/// 读共享写缓存叠加：返回 `Ok(None)` 表示该路径尚无缓存项，调用方应回退盘读。
#[cfg(feature = "aurorafs-rw")]
pub fn cache_file_read(port: u8, path: &[u8], pos: usize, dst: &mut [u8], disk: &dyn Block) -> Result<Option<usize>, super::vfs_ro::VfsError> {
    super::aurorafs_writebuf::cached_read(port, path, pos, dst, disk).transpose()
}

/// 写共享写缓存（按游标位置覆盖写，首次写某路径时惰性查询一次盘上基线 inode 数据位置）。
#[cfg(feature = "aurorafs-rw")]
pub fn cache_file_write(port: u8, path: &[u8], pos: usize, src: &[u8], disk: &dyn Block) -> Result<usize, super::vfs_ro::VfsError> {
    let (mut data_lba, mut size) = (0u64, 0usize);
    if !super::aurorafs_writebuf::has_entry(port, path) {
        if let Ok(path_str) = core::str::from_utf8(path) {
            if let Ok(AuroraOpened::File { cursor, stat }) = open(disk, port, path_str) {
                data_lba = cursor.data_lba;
                size = stat.size as usize;
            }
        }
    }
    let r = super::aurorafs_writebuf::cached_write(port, path, pos, src, data_lba, size, disk);
    if path.windows(7).any(|w| w == b"APPTEST") {
        if let Ok(s) = core::str::from_utf8(path) {
        }
    }
    r
}

/// `fsync` 显式落盘：COW 事务发布共享缓存脏数据；成功才清脏缓存，失败保留全部未落盘字节。
/// 外层 `with_txn_lock` 持 RANK_FS_TXN(2)；快照时短暂取 writebuf(18)（2→18 合法），块 I/O 发布前已放掉 18。
/// ADR-885 S1.3：探测给定块视图是否为可挂载的 AuroraFS 卷（直读 superblock + 根清单校验，不碰缓存）。
#[cfg(feature = "aurorafs-rw")]
pub fn probe_aurorafs_volume(disk: &dyn Block) -> bool {
    let Ok(store) = aurora_store_rw(disk) else { return false };
    let Ok(selected) = host_aurorafs::read_transaction(&store) else { return false };
    let root_lba = selected.root.superblock.root_lba;
    let generation = selected.root.superblock.root_generation;
    host_aurorafs::namespace::Namespace::mount(&store, root_lba, generation).is_ok()
}

#[cfg(feature = "aurorafs-rw")]
pub fn fsync_cached_file(port: u8, path: &[u8]) -> bool {
    let disk = super::vfs::AhciDisk { port };
    fsync_cached_file_on(&disk, port, path)
}

/// ADR-885 S1.3：在指定块视图（整盘或 PartitionView）上执行 fsync 提交，供根后端复用。
#[cfg(feature = "aurorafs-rw")]
pub fn fsync_cached_file_on(disk: &dyn Block, port: u8, path: &[u8]) -> bool {
    let Ok(path_str) = core::str::from_utf8(path) else { return false };
    super::aurorafs_writebuf::with_txn_lock(|scratch| {
        let Some(info) = super::aurorafs_writebuf::snapshot_entry(port, path, scratch) else {
            return true;
        };
        if super::aurorafs_writebuf::fill_uncached_pages(&info, scratch, disk).is_err() {
            crate::log_warn!("aurora-fsync: 快照回退读失败 path={}，保留脏缓存", path_str);
            return false;
        }
        match write_file_ex(disk, path_str, &scratch[..info.snap_size], info.disk_data_lba) {
            WriteOutcome::Ok { data_lba, .. } => {
                super::aurorafs_writebuf::complete_fsync(port, path, info.snap_seq, info.snap_size, data_lba);
                crate::log_info!("aurora-fsync: 提交成功 path={} 字节={} data_lba={}", path_str, info.snap_size, data_lba);
                true
            }
            _ => {
                crate::log_warn!("aurora-fsync: COW 提交失败 path={}（保留脏缓存）", path_str);
                false
            }
        }
    })
}

/// 缓存无项时的游标盘读：若游标因外部 COW 提交世代过期，按路径重开最新代并把流校验器重算到当前偏移再读。
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
pub fn cursor_read_fresh(disk: &dyn Block, path: &str, c: &mut AuroraCursor, dst: &mut [u8]) -> Result<usize, super::vfs_ro::VfsError> {
    match c.read_chunk(disk, dst) {
        Ok(n) => Ok(n),
        Err(_) => {
            let AuroraOpened::File { cursor: mut fresh, .. } = open(disk, c.port, path)? else {
                return Err(super::vfs_ro::VfsError::Aurora);
            };
            let target = c.position.min(fresh.size);
            fresh.seek(disk, target)?;
            let n = fresh.read_chunk(disk, dst)?;
            fresh.revision = c.revision;
            *c = fresh;
            Ok(n)
        }
    }
}

// ===================== ADR-885（S1.2）：AuroraFS 命名空间 COW 事务入口 =====================

#[cfg(feature = "aurorafs-rw")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NsError {
    BadPath,
    TooLong,
    NotFound,
    Exists,
    IsDir,
    TooLarge,
    NoSpace,
    Unsupported,
    CrossDevice,
    Io,
}

#[cfg(feature = "aurorafs-rw")]
pub enum NsOp<'a> {
    Mkdir(&'a str),
    Rename(&'a str, &'a str),
    Unlink(&'a str),
    Truncate(&'a str, u64),
}

#[cfg(feature = "aurorafs-rw")]
fn map_exec_err<E>(e: host_aurorafs::write::ExecError<E>) -> NsError {
    use host_aurorafs::write::{ExecError, WriteError};
    match e {
        ExecError::Check(WriteError::AlreadyExists) => NsError::Exists,
        ExecError::Check(WriteError::NotFound) | ExecError::Check(WriteError::NoParent) => NsError::NotFound,
        ExecError::Check(WriteError::BadPath(_)) | ExecError::Check(WriteError::InodeMismatch) => NsError::BadPath,
        ExecError::Check(WriteError::TooLarge) => NsError::TooLarge,
        ExecError::Check(WriteError::NoSpace)
        | ExecError::AllocData
        | ExecError::AllocInode
        | ExecError::AllocManifest => NsError::NoSpace,
        _ => NsError::Io,
    }
}

/// 在已恢复的当前事务根上执行一个命名空间 COW 事务（内部含 `publish_data_object_transaction` 与 flush）。
/// 调用方负责在外层用 `with_txn_lock` 串行化并发事务。
#[cfg(feature = "aurorafs-rw")]
fn err_tag<E>(e: &host_aurorafs::write::ExecError<E>) -> &'static str {
    use host_aurorafs::write::ExecError;
    match e {
        ExecError::BTreeOpen => "BTreeOpen",
        ExecError::BTreeInsert(_) => "BTreeInsert",
        ExecError::Store(_) => "Store",
        ExecError::ManifestWrite => "ManifestWrite",
        ExecError::Publish => "Publish",
        ExecError::AllocData | ExecError::AllocInode | ExecError::AllocManifest => "Alloc",
        ExecError::Check(_) => "Check",
        _ => "Other",
    }
}

#[cfg(feature = "aurorafs-rw")]
fn log_map_err<E>(e: host_aurorafs::write::ExecError<E>) -> NsError {
    let nse = map_exec_err_val(&e);
    fn map_exec_err_val<E2>(e: &host_aurorafs::write::ExecError<E2>) -> NsError { match e { host_aurorafs::write::ExecError::Check(we) => map_we(we), host_aurorafs::write::ExecError::AllocData | host_aurorafs::write::ExecError::AllocInode | host_aurorafs::write::ExecError::AllocManifest => NsError::NoSpace, _ => NsError::Io } }
    fn map_we(we: &host_aurorafs::write::WriteError) -> NsError { match we { host_aurorafs::write::WriteError::AlreadyExists => NsError::Exists, host_aurorafs::write::WriteError::NotFound | host_aurorafs::write::WriteError::NoParent => NsError::NotFound, host_aurorafs::write::WriteError::BadPath(_) | host_aurorafs::write::WriteError::InodeMismatch => NsError::BadPath, host_aurorafs::write::WriteError::TooLarge => NsError::TooLarge, host_aurorafs::write::WriteError::NoSpace => NsError::NoSpace } }
    if nse != NsError::NotFound {
        crate::log_warn!("aurora-ns: 事务错误 tag={} => {:?}", err_tag(&e), nse);
    }
    nse
}

#[cfg(feature = "aurorafs-rw")]
pub fn ns_apply(disk: &dyn Block, op: NsOp<'_>) -> Result<u64, NsError> {
    let store = aurora_store_rw(disk).map_err(|_| NsError::Io)?;
    let mut txn = host_aurorafs::read_transaction(&store).map_err(|_| NsError::Io)?;
    let manifest_lba = txn.root.superblock.root_lba + 1;
    let manifest = {
        let mut bytes = [0u8; host_aurorafs::SLOT_BYTES];
        store.read_data(manifest_lba, &mut bytes).map_err(|_| NsError::Io)?;
        host_aurorafs::namespace::decode_manifest(&bytes).map_err(|_| NsError::Io)?
    };
    let mut root = manifest.btree_root_lba;
    let mut allocator = CowNodeAllocator::<ALLOC_BLOCKS>::new();
    allocator.restore_record(txn.allocator).map_err(|_| NsError::Io)?;
    let lookup_root = txn.root.superblock.root_lba;
    let lookup_gen = txn.root.superblock.root_generation;
    let ns = host_aurorafs::namespace::Namespace::mount(&store, lookup_root, lookup_gen).map_err(|_| NsError::Io)?;
    let record_after = host_aurorafs::btree::NodeAllocator::record(&allocator).unwrap_or(txn.allocator);
    let entry_count = manifest.entry_count;
    let tx_gen = txn.root.superblock.generation;

    match op {
        NsOp::Mkdir(path) => {
            if path.len() > host_aurorafs::namespace::PATH_CAPACITY {
                return Err(NsError::TooLong);
            }
            host_aurorafs::write::execute_mkdir(
                &store, &mut allocator, &mut root, &mut txn, path.as_bytes(),
                tx_gen, record_after, entry_count,
                |q| {
                    if q == b"/" {
                        Some(host_aurorafs::namespace::InodeRecord {
                            kind: host_aurorafs::namespace::EntryKind::Dir,
                            path: {
                                let mut p = [0u8; host_aurorafs::namespace::PATH_FIELD_BYTES];
                                p[0] = b'/';
                                p
                            },
                            path_len: 1,
                            data_lba: 0,
                            size_bytes: 0,
                            mode: 0,
                        })
                    } else {
                        ns.lookup(q).ok().flatten()
                    }
                },
            )
            .map(|r| {
                crate::log_info!("aurora-ns: mkdir ok path={} inode_lba={}", path, r.inode_lba);
                0u64
            })
            .map_err(log_map_err)
        }
        NsOp::Unlink(path) => {
            if path.len() > host_aurorafs::namespace::PATH_CAPACITY {
                return Err(NsError::TooLong);
            }
            let exists = ns.lookup(path.as_bytes()).ok().flatten().is_some();
            if !exists {
                return Err(NsError::NotFound);
            }
            host_aurorafs::write::execute_unlink(
                &store, &mut allocator, &mut root, &mut txn, path.as_bytes(),
                tx_gen, record_after, entry_count,
            )
            .map(|_| 0u64)
            .map_err(log_map_err)
        }
        NsOp::Rename(old, new) => {
            if old.len() > host_aurorafs::namespace::PATH_CAPACITY || new.len() > host_aurorafs::namespace::PATH_CAPACITY {
                return Err(NsError::TooLong);
            }
            // 防目录成环：禁止把目录改名为自身或其后代子路径
            if old != "/" && new.starts_with(old) && new.as_bytes().get(old.len()) == Some(&b'/') {
                return Err(NsError::BadPath);
            }
            let Some((src_inode_lba, _)) = ns.lookup_at(old.as_bytes()).ok().flatten() else {
                return Err(NsError::NotFound);
            };
            if ns.lookup(new.as_bytes()).ok().flatten().is_some() {
                return Err(NsError::Exists);
            }
            host_aurorafs::write::execute_rename(
                &store, &mut allocator, &mut root, &mut txn, old.as_bytes(), new.as_bytes(),
                src_inode_lba, tx_gen, record_after, entry_count,
            )
            .map(|_| 0u64)
            .map_err(log_map_err)
        }
        NsOp::Truncate(path, len) => {
            if path.len() > host_aurorafs::namespace::PATH_CAPACITY {
                return Err(NsError::TooLong);
            }
            let Some(inode) = ns.lookup(path.as_bytes()).ok().flatten() else {
                return Err(NsError::NotFound);
            };
            if inode.kind != host_aurorafs::namespace::EntryKind::File {
                return Err(NsError::IsDir);
            }
            host_aurorafs::write::execute_truncate(
                &store, &mut allocator, &mut root, &mut txn, path.as_bytes(),
                len, inode.size_bytes, tx_gen, record_after, entry_count,
            )
            .map(|r| r.new_len)
            .map_err(log_map_err)
        }
    }
}
