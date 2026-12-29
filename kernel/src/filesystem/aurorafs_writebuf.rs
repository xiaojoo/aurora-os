//! ADR-885：AuroraFS **按 `(port, path)` 共享的稀疏页写缓存**（替代 ADR-335/336 的句柄私有槽链）。
//!
//! 语义（用户裁决「共享写缓存 + fsync 落盘」）：
//! - `write` 写入按 `(port, path)` 共享的缓存页，**不 close 也不 fsync 即可被后续同路径 `read` 叠加读到**；
//! - `close` 只释放句柄资源，**不丢弃未落盘脏缓存**；进程崩溃/句柄全关后数据仍在内核缓存中；
//! - 只有显式 `fsync`（syscall 98）触发 COW 事务落盘；掉电回退上一成功提交代；
//! - 容量硬上界：16 个 4 KiB 页槽（共 64 KiB，`MAX_WRITEBUF` 值不变），可缓存文件大小上限
//!   `MAX_CACHED_FILE_BYTES = 65536` 字节。超限或池槽不足在写入前**原子预检拒绝**，不留下半截修改。
//!
//! 锁序纪律（硬约束）：
//! - 本模块 `TABLE` 为 `RANK_WRITEBUF(18)`，**锁内只做纯内存元数据与 `memcpy`，严禁发起块 I/O**；
//! - 页入缓存采用「`ready=false` 占位 → 放锁从盘读页 → 取锁置 `ready=true`」三段协议，
//!   读者只认 `ready=true` 槽，绝不读到半填页；
//! - `fsync` 在 `RANK_FS_TXN(2)` 外层锁内只**短暂**取本锁做快照（2→18 合法递增），
//!   放掉本锁后才做 COW 块 I/O 发布。

use crate::filesystem::vfs::{Block, BlockError, SECTOR_BYTES};
use crate::filesystem::vfs_ro::VfsError;
use crate::sync::{IrqSpinLock, LockRank, RANK_FS_TXN, RANK_HANDLE};

pub const MAX_WRITEBUF: usize = 16;
pub const BUF_BYTES: usize = 4096;
pub const PATH_BYTES: usize = 128;
/// 兼容旧常量名（值仍为 16）：仅用于测试计算 64 KiB 超限字节数。
pub const MAX_CHAIN_SLOTS: usize = MAX_WRITEBUF;
/// 可缓存/可经快照组装提交的单文件最大字节数（16 页 × 4096B）。
pub const MAX_CACHED_FILE_BYTES: usize = 65536;
const MAX_PAGES_PER_FILE: usize = MAX_CACHED_FILE_BYTES / BUF_BYTES;

pub const RANK_WRITEBUF: LockRank = LockRank(18);
pub const _LOCK_ORDER_GUARD: () = assert!(RANK_WRITEBUF.0 < RANK_HANDLE.0);

#[derive(Debug)]
pub enum BufError {
    NoSlot,
    BadSlot,
    TooLarge,
    Empty,
    Busy,
}

#[derive(Clone, Copy)]
struct CacheEntry {
    used: bool,
    port: u8,
    path: [u8; PATH_BYTES],
    path_len: usize,
    /// 当前逻辑文件大小（含未落盘脏写）。
    size: usize,
    /// 最近一次盘上（或已落盘）数据的数据字节数与数据头 LBA（`disk_data_lba == 0` 表示盘上尚无 inode）。
    disk_size: usize,
    disk_data_lba: u64,
    dirty: bool,
    write_seq: u64,
}

impl CacheEntry {
    const EMPTY: Self = Self {
        used: false,
        port: 0,
        path: [0u8; PATH_BYTES],
        path_len: 0,
        size: 0,
        disk_size: 0,
        disk_data_lba: 0,
        dirty: false,
        write_seq: 0,
    };
}

struct PageSlot {
    used: bool,
    ready: bool,
    entry: u8,
    page_index: u8,
    seq: u64,
    buf: [u8; BUF_BYTES],
}

impl PageSlot {
    const EMPTY: Self = Self {
        used: false,
        ready: false,
        entry: 0,
        page_index: 0,
        seq: 0,
        buf: [0u8; BUF_BYTES],
    };
}

struct Table {
    entries: [CacheEntry; MAX_WRITEBUF],
    pages: [PageSlot; MAX_WRITEBUF],
}

impl Table {
    const fn empty() -> Self {
        Self {
            entries: [CacheEntry::EMPTY; MAX_WRITEBUF],
            pages: [PageSlot::EMPTY; MAX_WRITEBUF],
        }
    }
}

static TABLE: IrqSpinLock<Table> = IrqSpinLock::new(RANK_WRITEBUF, Table::empty());

fn entry_index(tab: &Table, port: u8, path: &[u8]) -> Option<usize> {
    tab.entries.iter().position(|e| {
        e.used && e.port == port && e.path_len == path.len() && e.path[..e.path_len] == *path
    })
}

fn find_ready_page(tab: &Table, ei: usize, page_index: u8) -> Option<usize> {
    tab.pages.iter().position(|s| {
        s.used && s.ready && s.entry as usize == ei && s.page_index == page_index
    })
}

fn find_any_page(tab: &Table, ei: usize, page_index: u8) -> Option<usize> {
    tab.pages.iter().position(|s| {
        s.used && s.entry as usize == ei && s.page_index == page_index
    })
}

/// 从盘上原 inode 的 payload 扇区读取文件区间字节（超出 `disk_size` 部分填 0；`data_lba == 0` 全填 0）。
/// 纯扇区读，锁外调用。
pub fn read_from_disk_file(
    disk: &dyn Block,
    data_lba: u64,
    disk_size: usize,
    file_off: usize,
    out: &mut [u8],
) -> Result<(), BlockError> {
    out.fill(0);
    if data_lba == 0 || file_off >= disk_size || out.is_empty() {
        return Ok(());
    }
    let n = out.len().min(disk_size - file_off);
    let mut off = 0usize;
    let mut sec = [0u8; SECTOR_BYTES];
    while off < n {
        let cur_file = file_off + off;
        let sector_index = (cur_file / SECTOR_BYTES) as u64;
        let in_sector = cur_file % SECTOR_BYTES;
        let take = (SECTOR_BYTES - in_sector).min(n - off);
        let lba = data_lba
            .checked_add(1)
            .and_then(|v| v.checked_add(sector_index))
            .ok_or(BlockError::Refused)?;
        disk.read_sectors(lba, &mut sec)?;
        out[off..off + take].copy_from_slice(&sec[in_sector..in_sector + take]);
        off += take;
    }
    Ok(())
}

pub fn has_entry(port: u8, path: &[u8]) -> bool {
    let mut g = TABLE.lock();
    entry_index(g.get(), port, path).is_some()
}

/// 当前缓存项逻辑大小（含未落盘脏写）；无缓存项返回 None。
pub fn entry_size(port: u8, path: &[u8]) -> Option<usize> {
    let mut g = TABLE.lock();
    let tab = g.get();
    let idx = entry_index(tab, port, path)?;
    Some(tab.entries[idx].size)
}

/// 供目录枚举合并的待提交脏文件快照（ADR-902）。
#[derive(Clone, Copy)]
pub struct PendingEntry {
    pub path: [u8; PATH_BYTES],
    pub path_len: usize,
    pub size: usize,
}

/// 按固定槽序返回第 `index` 个脏缓存项；非脏项（仅 open 未写）不暴露为目录项。
pub fn pending_entry(port: u8, index: usize) -> Option<PendingEntry> {
    let mut g = TABLE.lock();
    let tab = g.get();
    let e = *tab.entries.get(index)?;
    if !e.used || e.port != port || !e.dirty {
        return None;
    }
    let mut path = [0u8; PATH_BYTES];
    path[..e.path_len].copy_from_slice(&e.path[..e.path_len]);
    Some(PendingEntry { path, path_len: e.path_len, size: e.size })
}

/// 读叠加：若该 `(port, path)` 存在缓存项则返回 `Some(Ok(n))`（或盘回退错误）；无缓存项返回 `None`。
/// 按页逐段处理：命中 ready 槽在锁内 memcpy；未命中页放锁直读盘上 payload 扇区。
pub fn cached_read(
    port: u8,
    path: &[u8],
    pos: usize,
    dst: &mut [u8],
    disk: &dyn Block,
) -> Option<Result<usize, VfsError>> {
    if dst.is_empty() {
        return None;
    }
    // 有缓存项才开始；读期间若 write_seq 变化（并发新写或 fsync 清理）有限重读保证一致视图。
    for attempt in 0..3 {
        let (ei, size, disk_data_lba, disk_size, seq0) = {
            let mut g = TABLE.lock();
            let tab = g.get();
            let Some(idx) = entry_index(tab, port, path) else { return None };
            let e = &tab.entries[idx];
            (idx, e.size, e.disk_data_lba, e.disk_size, e.write_seq)
        };
        let _ = ei;
        if pos >= size {
            return Some(Ok(0));
        }
        let want = dst.len().min(size - pos);
        let mut done = 0usize;
        while done < want {
            let abs = pos + done;
            let page_index = (abs / BUF_BYTES) as u8;
            let page_off = abs % BUF_BYTES;
            let seg = (want - done).min(BUF_BYTES - page_off);
            let mut hit = false;
            {
                let mut g = TABLE.lock();
                let tab = g.get();
                if let Some(pidx) = find_ready_page(tab, ei, page_index) {
                    let s = &tab.pages[pidx];
                    if s.seq <= seq0 {
                        dst[done..done + seg].copy_from_slice(&s.buf[page_off..page_off + seg]);
                        hit = true;
                    }
                }
            }
            if !hit {
                if read_from_disk_file(disk, disk_data_lba, disk_size, abs, &mut dst[done..done + seg]).is_err() {
                    return Some(Err(VfsError::Aurora));
                }
            }
            done += seg;
        }
        let unchanged = {
            let mut g = TABLE.lock();
            let tab = g.get();
            match entry_index(tab, port, path) {
                Some(idx) => tab.entries[idx].write_seq == seq0,
                None => false,
            }
        };
        if unchanged || attempt == 2 {
            return Some(Ok(want));
        }
    }
    Some(Ok(0))
}

/// 写入共享写缓存：支持任意偏移覆盖写与越 EOF 稀疏扩展，游标推进由句柄票层负责。
/// 单次 `src` 对缓存写入**原子**：槽位预检或读页失败会完整回滚本次占位槽，不留下半截修改。
pub fn cached_write(
    port: u8,
    path: &[u8],
    pos: usize,
    src: &[u8],
    init_data_lba: u64,
    init_disk_size: usize,
    disk: &dyn Block,
) -> Result<usize, VfsError> {
    if src.is_empty() {
        return Ok(0);
    }
    if path.is_empty() || path.len() > PATH_BYTES {
        return Err(VfsError::Aurora);
    }
    let end = pos.checked_add(src.len()).ok_or(VfsError::BadOffset)?;
    if end > MAX_CACHED_FILE_BYTES {
        return Err(VfsError::BadOffset);
    }
    let first_page = pos / BUF_BYTES;
    let last_page = (end - 1) / BUF_BYTES;
    if last_page >= MAX_PAGES_PER_FILE {
        return Err(VfsError::BadOffset);
    }

    // 阶段 1：锁内预检 entry 与全部涉及页槽；不足则完整回滚本次占位，零外部修改。
    let mut slot_for_page = [usize::MAX; MAX_PAGES_PER_FILE];
    let mut allocated: [usize; MAX_PAGES_PER_FILE] = [usize::MAX; MAX_PAGES_PER_FILE];
    let mut alloc_count = 0usize;
    let mut created_entry: Option<usize> = None;
    {
        let mut g = TABLE.lock();
        let tab = g.get();
        let ei = match entry_index(tab, port, path) {
            Some(idx) => idx,
            None => {
                let Some(free_e) = tab.entries.iter().position(|e| !e.used) else {
                    return Err(VfsError::Aurora);
                };
                let e = &mut tab.entries[free_e];
                *e = CacheEntry {
                    used: true,
                    port,
                    path: {
                        let mut p = [0u8; PATH_BYTES];
                        p[..path.len()].copy_from_slice(path);
                        p
                    },
                    path_len: path.len(),
                    size: init_disk_size,
                    disk_size: init_disk_size,
                    disk_data_lba: init_data_lba,
                    dirty: false,
                    write_seq: 0,
                };
                created_entry = Some(free_e);
                free_e
            }
        };
        for pi in first_page..=last_page {
            if let Some(pidx) = find_any_page(tab, ei, pi as u8) {
                slot_for_page[pi] = pidx;
            } else {
                let Some(free_p) = tab.pages.iter().position(|s| !s.used) else {
                    // 池满：回滚本次已分配的占位页与新 entry
                    for &ap in allocated.iter().filter(|&&x| x != usize::MAX) {
                        tab.pages[ap] = PageSlot::EMPTY;
                    }
                    if let Some(ce) = created_entry {
                        tab.entries[ce] = CacheEntry::EMPTY;
                    }
                    return Err(VfsError::Aurora);
                };
                tab.pages[free_p] = PageSlot {
                    used: true,
                    ready: false,
                    entry: ei as u8,
                    page_index: pi as u8,
                    seq: 0,
                    buf: [0u8; BUF_BYTES],
                };
                slot_for_page[pi] = free_p;
                allocated[alloc_count] = free_p;
                alloc_count += 1;
            }
        }
    }

    // 阶段 2：锁外把本次新占位的页从盘读出原始字节并填入 ready。
    let (base_data_lba, base_disk_size) = {
        let mut g = TABLE.lock();
        let tab = g.get();
        // 找到该路径 entry 的盘上基线（可能是刚建的，也可能本来就有）
        match entry_index(tab, port, path) {
            Some(idx) => (tab.entries[idx].disk_data_lba, tab.entries[idx].disk_size),
            None => (init_data_lba, init_disk_size),
        }
    };
    for k in 0..alloc_count {
        let sidx = allocated[k];
        let pidx_in_file = {
            let mut g = TABLE.lock();
            let tab = g.get();
            tab.pages[sidx].page_index
        };
        let mut page_buf = [0u8; BUF_BYTES];
        if read_from_disk_file(
            disk,
            base_data_lba,
            base_disk_size,
            pidx_in_file as usize * BUF_BYTES,
            &mut page_buf,
        ).is_err() {
            // 回滚本次占位页与新 entry，保留既有缓存不受影响
            let mut g = TABLE.lock();
            let tab = g.get();
            for &ap in allocated.iter().filter(|&&x| x != usize::MAX) {
                tab.pages[ap] = PageSlot::EMPTY;
            }
            if let Some(ce) = created_entry {
                let has_other = tab.pages.iter().any(|s| s.used && s.entry as usize == ce);
                if !has_other {
                    tab.entries[ce] = CacheEntry::EMPTY;
                }
            }
            return Err(VfsError::Aurora);
        }
        {
            let mut g = TABLE.lock();
            let tab = g.get();
            let s = &mut tab.pages[sidx];
            s.buf.copy_from_slice(&page_buf);
            s.ready = true;
        }
    }

    // 阶段 3：统一把 `src` 各页片段写入已 ready 槽并更新逻辑大小与脏标记。
    {
        let mut g = TABLE.lock();
        let tab = g.get();
        let Some(ei) = entry_index(tab, port, path) else {
            return Err(VfsError::Aurora);
        };
        let new_seq = tab.entries[ei].write_seq.wrapping_add(1);
        let mut cursor = pos;
        let mut off = 0usize;
        while cursor < end {
            let pi = cursor / BUF_BYTES;
            let poff = cursor % BUF_BYTES;
            let take = (BUF_BYTES - poff).min(end - cursor);
            let sidx = slot_for_page[pi];
            if sidx == usize::MAX {
                return Err(VfsError::Aurora);
            }
            tab.pages[sidx].buf[poff..poff + take].copy_from_slice(&src[off..off + take]);
            tab.pages[sidx].seq = new_seq;
            tab.pages[sidx].ready = true;
            cursor += take;
            off += take;
        }
        let e = &mut tab.entries[ei];
        if end > e.size {
            e.size = end;
        }
        e.dirty = true;
        e.write_seq = new_seq;
    }
    Ok(src.len())
}

/// 供 `fsync` 快照的元数据（不含大数组，避免栈拷贝 64 KiB）。
#[derive(Clone, Copy, Debug)]
pub struct SnapInfo {
    pub snap_size: usize,
    pub filled: [bool; MAX_PAGES_PER_FILE],
    pub snap_seq: u64,
    pub disk_data_lba: u64,
    pub disk_size: usize,
}

/// 在 `RANK_WRITEBUF(18)` 锁内把命中页拷入调用方 `out`（由 `RANK_FS_TXN(2)` 保护），
/// 未命中页在 `filled` 中标记 `false` 由调用方放锁后从盘补齐。
/// 无脏缓存返回 `None`。
pub fn snapshot_entry(port: u8, path: &[u8], out: &mut [u8]) -> Option<SnapInfo> {
    let mut g = TABLE.lock();
    let tab = g.get();
    let idx = entry_index(tab, port, path)?;
    let e = tab.entries[idx];
    if !e.dirty {
        return None;
    }
    let snap_size = e.size.min(out.len());
    let mut filled = [false; MAX_PAGES_PER_FILE];
    for p in 0..MAX_PAGES_PER_FILE {
        let start = p * BUF_BYTES;
        if start >= snap_size {
            break;
        }
        let len = BUF_BYTES.min(snap_size - start);
        if let Some(pidx) = find_ready_page(tab, idx, p as u8) {
            out[start..start + len].copy_from_slice(&tab.pages[pidx].buf[..len]);
            filled[p] = true;
        }
    }
    Some(SnapInfo {
        snap_size,
        filled,
        snap_seq: e.write_seq,
        disk_data_lba: e.disk_data_lba,
        disk_size: e.disk_size,
    })
}

/// 放掉 `RANK_WRITEBUF(18)` 后补齐未命中页的盘上字节（锁外盘 I/O）。
pub fn fill_uncached_pages(info: &SnapInfo, out: &mut [u8], disk: &dyn Block) -> Result<(), BlockError> {
    for p in 0..MAX_PAGES_PER_FILE {
        if info.filled[p] {
            continue;
        }
        let start = p * BUF_BYTES;
        if start >= info.snap_size {
            break;
        }
        let len = BUF_BYTES.min(info.snap_size - start);
        read_from_disk_file(disk, info.disk_data_lba, info.disk_size, start, &mut out[start..start + len])?;
    }
    Ok(())
}

/// COW 发布成功后回收已提交的页（`seq <= snap_seq`）。
/// 若期间无并发新写则整项清除（后续读回真盘新数据，避免陈旧盘指针）；有新写则更新基线保留新脏页。
pub fn complete_fsync(port: u8, path: &[u8], snap_seq: u64, snap_size: usize, new_data_lba: u64) {
    let mut g = TABLE.lock();
    let tab = g.get();
    let Some(ei) = entry_index(tab, port, path) else { return };
    for s in tab.pages.iter_mut() {
        if s.used && s.entry as usize == ei && s.seq <= snap_seq {
            *s = PageSlot::EMPTY;
        }
    }
    let remaining = tab.pages.iter().filter(|s| s.used && s.entry as usize == ei).count();
    let e = &mut tab.entries[ei];
    if e.write_seq == snap_seq && remaining == 0 {
        *e = CacheEntry::EMPTY;
    } else {
        e.disk_data_lba = new_data_lba;
        e.disk_size = snap_size;
        e.dirty = true;
    }
}

/// 丢弃指定 `(port, path)` 的全部缓存项与页槽（用于 `unlink`/`rename`/`truncate` 成功落盘后清除旧脏缓存，防复活）。
pub fn drop_entry(port: u8, path: &[u8]) {
    let mut g = TABLE.lock();
    let tab = g.get();
    if let Some(ei) = entry_index(tab, port, path) {
        for s in tab.pages.iter_mut() {
            if s.used && s.entry as usize == ei {
                *s = PageSlot::EMPTY;
            }
        }
        tab.entries[ei] = CacheEntry::EMPTY;
    }
}

/// 当前已占用页槽数（测试与诊断）。
pub fn used_slots() -> usize {
    let mut g = TABLE.lock();
    g.get().pages.iter().filter(|s| s.used).count()
}

// ===================== ADR-885：COW 写事务互斥锁（RANK_FS_TXN = 2） =====================

struct TxnLockState {
    scratch: [u8; MAX_CACHED_FILE_BYTES],
}

static TXN_LOCK: IrqSpinLock<TxnLockState> = IrqSpinLock::new(RANK_FS_TXN, TxnLockState {
    scratch: [0u8; MAX_CACHED_FILE_BYTES],
});

/// 持 `RANK_FS_TXN(2)` 执行闭包，向闭包提供锁独占的 64 KiB 提交快照缓冲（调用方负责在闭包内仅于快照阶段短暂取本模块 18 锁）。
pub fn with_txn_lock<R>(f: impl FnOnce(&mut [u8]) -> R) -> R {
    let mut g = TXN_LOCK.lock();
    f(&mut g.get().scratch)
}
