//! ADR-335：AuroraFS 用户态连续写的**写缓冲表**。
//!
//! ## 为什么单独一张表，而不是塞进 `AuroraCursor`
//!
//! `AuroraCursor` 是 `#[derive(Copy)]` 的（`ObjRef` 也是），每次传递按值复制。
//! 往里塞 4 KiB 缓冲会让每次复制都搬 4 KiB，而 `ObjRef` 在全局句柄表里。
//!
//! 这与 `ObjRef::Vmo` 的设计是同一个理由（`handle.rs` 注释原文）：
//! 「VMO 只存槽号，**本体在 `vmo.rs` 的表里**……这样 `close`/`revoke` 就不必在
//! HANDLE(35) 锁内丢一个持帧对象（那会是 35→20 的反向嵌套）」。
//!
//! `RANK_PIPE(19)` 是同类先例：Pipe 表 + 4 KiB 环形缓冲，rank **小于** `RANK_HANDLE(35)`，
//! 并有编译期断言 `_LOCK_ORDER_GUARD`。本模块照抄：`RANK_WRITEBUF(18)`。
//!
//! ## 语义（必须写清）
//!
//! **提交发生在 `commit`（`close` 时调），不是每次 `write`。**
//!
//! 这与 POSIX 不同：POSIX 保证 `write` 返回后数据已在内核里、进程崩溃不丢。
//! Aurora 走 `close` 提交，**这个保证不成立** —— 进程崩溃会丢掉缓冲里的数据。
//! 取这个取舍的理由：每次 `write` 都发一次完整事务（11 步）代价太高，
//! 且中途失败会在盘上留一串孤儿块。

use crate::sync::{IrqSpinLock, LockRank, RANK_HANDLE};

/// 与 `MAX_PIPES` 同量级：同时打开的 Aurora 写句柄不会很多。
pub const MAX_WRITEBUF: usize = 16;
/// 与 `host_aurorafs::write::MAX_OBJECT_BYTES` 一致 —— 超过本来就要分片，那是另一片。
pub const BUF_BYTES: usize = 4096;
pub const RANK_WRITEBUF: LockRank = LockRank(18);

/// 编译期锁序断言：写缓冲表必须在 `RANK_HANDLE` **之前**取（与 `RANK_PIPE` 同一条）。
pub const _LOCK_ORDER_GUARD: () = assert!(RANK_WRITEBUF.0 < RANK_HANDLE.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufError {
    /// 表满
    NoSlot,
    /// 槽号越界或未被占用
    BadSlot,
    /// 超出 `BUF_BYTES`
    TooLarge,
    /// 没有待提交的数据
    Empty,
}

struct Slot {
    used: bool,
    len: usize,
    /// 提交目标：路径（绝对、以 NUL 结尾）。**这是写缓冲唯一需要的元数据** ——
    /// port 与分区在 `commit` 时由调用方重新给出，不缓存在这里（缓存会过期）。
    path: [u8; PATH_BYTES],
    path_len: usize,
    buf: [u8; BUF_BYTES],
}

pub const PATH_BYTES: usize = 128;

impl Slot {
    const EMPTY: Self = Self {
        used: false,
        len: 0,
        path: [0u8; PATH_BYTES],
        path_len: 0,
        buf: [0u8; BUF_BYTES],
    };
}

struct Table {
    slots: [Slot; MAX_WRITEBUF],
}

impl Table {
    const fn empty() -> Self {
        Self { slots: [Slot::EMPTY; MAX_WRITEBUF] }
    }
}

static TABLE: IrqSpinLock<Table> = IrqSpinLock::new(RANK_WRITEBUF, Table::empty());

/// 分配一个写缓冲槽，并记下提交目标路径。
pub fn open(path: &[u8]) -> Result<u8, BufError> {
    if path.is_empty() || path.len() > PATH_BYTES {
        return Err(BufError::TooLarge);
    }
    let mut t = TABLE.lock();
    let Some(idx) = t.get().slots.iter().position(|s| !s.used) else {
        return Err(BufError::NoSlot);
    };
    t.get().slots[idx].used = true;
    t.get().slots[idx].len = 0;
    t.get().slots[idx].path[..path.len()].copy_from_slice(path);
    t.get().slots[idx].path_len = path.len();
    Ok(idx as u8)
}

/// 追加数据。**只进内存，不碰盘。**
pub fn append(slot: u8, src: &[u8]) -> Result<usize, BufError> {
    let mut t = TABLE.lock();
    let s = t.get().slots.get_mut(slot as usize).ok_or(BufError::BadSlot)?;
    if !s.used {
        return Err(BufError::BadSlot);
    }
    if s.len + src.len() > BUF_BYTES {
        return Err(BufError::TooLarge);
    }
    s.buf[s.len..s.len + src.len()].copy_from_slice(src);
    s.len += src.len();
    Ok(src.len())
}

/// 取出待提交的数据（拷贝到 `out`），返回 `(字节数, 路径长度)`。
///
/// **不清空槽** —— 提交成功后由调用方 `release`。这样「提交失败」时数据还在，
/// 调用方可以决定重试还是丢弃，而不是被静默丢掉。
pub fn peek(slot: u8, out: &mut [u8; BUF_BYTES], path: &mut [u8; PATH_BYTES]) -> Result<(usize, usize), BufError> {
    let mut t = TABLE.lock();
    let s = t.get().slots.get(slot as usize).ok_or(BufError::BadSlot)?;
    if !s.used {
        return Err(BufError::BadSlot);
    }
    if s.len == 0 {
        return Err(BufError::Empty);
    }
    out[..s.len].copy_from_slice(&s.buf[..s.len]);
    path[..s.path_len].copy_from_slice(&s.path[..s.path_len]);
    Ok((s.len, s.path_len))
}

/// 释放槽（提交成功后调用；失败路径也要调，否则槽会泄漏）。
pub fn release(slot: u8) -> Result<(), BufError> {
    let mut t = TABLE.lock();
    let s = t.get().slots.get_mut(slot as usize).ok_or(BufError::BadSlot)?;
    if !s.used {
        return Err(BufError::BadSlot);
    }
    *s = Slot::EMPTY;
    Ok(())
}

/// 当前占用数（诊断用）。
pub fn used_slots() -> usize {
    let mut t = TABLE.lock();
    t.get().slots.iter().filter(|s| s.used).count()
}
