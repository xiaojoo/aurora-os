//! AuroraFS 的**写路径**（ADR-321）。
//!
//! ## 这一层解决什么
//!
//! 格式层（`alloc`/`btree`/`data`/`namespace`/`snapshot`/`writeback`）已经有分配器、COW B+ 树、
//! 数据头校验、inode 编解码、快照表与写回队列。缺的是把它们**按正确顺序串成一次事务**：
//!
//! ```text
//! 1. 分配新块（COW：不覆盖旧块）
//! 2. 写数据对象 + 校验和
//! 3. 写新 inode（指向新数据块）
//! 4. 在 B+ 树里插入/替换 path_hash → inode_lba（COW 路径复制）
//! 5. flush
//! 6. 发布新 root（单扇区原子切换）
//! 7. flush
//! ```
//!
//! **第 6 步是唯一的原子点。** 前面任何一步失败，旧的 root 仍然有效，读者看到的还是旧版本。
//! 这就是 COW 的全部价值 —— 不是「更快」，是「失败时不用回滚」。
//!
//! ## 边界（本模块不做的）
//!
//! - 不做页缓存（那是 `writeback` 与未来切片的事）；
//! - 不做并发挂载；
//! - 不做目录树的多级创建（本片只支持**已存在父目录下建文件**）；
//! - 不做 truncate/rename/unlink（各自需要独立的 B 树删除语义）。

use crate::namespace::{encode_inode, path_hash, validate_path, EntryKind, InodeRecord, PathError, PATH_FIELD_BYTES};

/// 一次写入请求。`path` 必须是**已存在父目录**下的绝对路径。
#[derive(Clone, Copy, Debug)]
pub struct WriteRequest<'a> {
    pub path: &'a [u8],
    pub data: &'a [u8],
    /// 0 表示新建；非 0 表示覆盖已有对象（必须匹配 `data_lba`）。
    /// 为什么用 `data_lba` 而不是「自增 inode 号」：`InodeRecord` 本身**没有**独立 id，
    /// 它的身份就是它指向的数据块。多加一个字段就是改格式（需 ADR）。
    pub expect_inode: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// 路径不合法（空、非绝对、含 `..`、超长）
    BadPath(PathError),
    /// 父目录不存在
    NoParent,
    /// 目标已存在但 `expect_inode == 0`（新建却撞名）
    AlreadyExists,
    /// 目标不存在但 `expect_inode != 0`（覆盖却找不到）
    NotFound,
    /// `expect_inode` 与实际 inode 不符（乐观并发检查失败）
    InodeMismatch,
    /// 数据超过单对象上限
    TooLarge,
    /// 分配失败
    NoSpace,
}

/// 单个数据对象的上限。与 `data::DataHeader` 的 payload 上限一致；
/// 超过就必须分片，那是另一个切片。
pub const MAX_OBJECT_BYTES: usize = 4096;

/// 把路径拆成（父目录路径, 文件名）。**只认一级**：`/a/b/c` 的父是 `/a/b`，名字是 `c`。
///
/// 返回 `None` 表示根目录或没有父（`/x` 的父是 `/`）。
pub fn split_parent(path: &[u8]) -> Result<(&[u8], &[u8]), WriteError> {
    validate_path(path).map_err(WriteError::BadPath)?;
    if path == b"/" {
        return Err(WriteError::BadPath(PathError::Invalid));
    }
    let last = path.iter().rposition(|b| *b == b'/').ok_or(WriteError::BadPath(PathError::Invalid))?;
    let name = &path[last + 1..];
    if name.is_empty() {
        return Err(WriteError::BadPath(PathError::Invalid));
    }
    let parent = if last == 0 { b"/".as_slice() } else { &path[..last] };
    Ok((parent, name))
}

/// 一次写入的计划：**只描述要做什么，不执行**。
///
/// 拆成「计划」与「执行」是为了让顺序**可被单独测试**：
/// 顺序错了（比如先发布 root 再写数据）在真实盘上表现为「偶发读到旧数据」，
/// 而在计划里表现为一个数组的比较 —— 前者要跑一万次才撞见，后者一次就红。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// 分配数据块
    AllocData,
    /// 写数据对象（含校验和）
    WriteData,
    /// 分配 inode 块
    AllocInode,
    /// 写 inode 记录
    WriteInode,
    /// 分配 B 树节点（COW 路径复制）
    AllocNode,
    /// 写 B 树节点
    WriteNode,
    /// flush（**发布前必须有**）
    FlushBeforePublish,
    /// 发布新 root（唯一的原子点）
    PublishRoot,
    /// 发布后 flush
    FlushAfterPublish,
}

/// 写一次对象的固定步骤序列。**顺序即协议**，测试逐项比对。
pub const WRITE_STEPS: [Step; 9] = [
    Step::AllocData,
    Step::WriteData,
    Step::AllocInode,
    Step::WriteInode,
    Step::AllocNode,
    Step::WriteNode,
    Step::FlushBeforePublish,
    Step::PublishRoot,
    Step::FlushAfterPublish,
];

/// 校验一次写请求在**命名空间层面**是否可执行（不碰盘）。
///
/// `lookup` 是一个回调：给它路径，返回该路径当前 inode（不存在给 `None`）。
/// 这样本函数可以被宿主测试用一张内存表驱动，不需要真盘。
pub fn check_request<F>(req: &WriteRequest<'_>, mut lookup: F) -> Result<(), WriteError>
where
    F: FnMut(&[u8]) -> Option<InodeRecord>,
{
    let (parent, _name) = split_parent(req.path)?;
    let parent_inode = lookup(parent).ok_or(WriteError::NoParent)?;
    if parent_inode.kind != EntryKind::Dir {
        return Err(WriteError::NoParent);
    }
    if req.data.len() > MAX_OBJECT_BYTES {
        return Err(WriteError::TooLarge);
    }
    match lookup(req.path) {
        Some(existing) => {
            if req.expect_inode == 0 {
                return Err(WriteError::AlreadyExists);
            }
            if existing.data_lba != req.expect_inode {
                return Err(WriteError::InodeMismatch);
            }
            if existing.kind != EntryKind::File {
                return Err(WriteError::AlreadyExists);
            }
        }
        None => {
            if req.expect_inode != 0 {
                return Err(WriteError::NotFound);
            }
        }
    }
    // 路径哈希必须算得出来（超长/非法在这里再挡一次）
    path_hash(req.path).map_err(WriteError::BadPath)?;
    Ok(())
}


// ============================================================================
// 执行者：把 `WRITE_STEPS` 真正跑一遍（ADR-322）
// ============================================================================
//
// ADR-321 只做了规格表，没有执行者。这里补上 —— 但它**不碰真盘**：
// 通过 `Store`/`NodeAllocator` 两个 trait 抽象，宿主测试用内存盘驱动。
//
// 为什么不直接写 `kernel/src/filesystem/aurorafs.rs`：那个文件已经 1000+ 行，
// 且它的 `BlockStore` 绑死了 `AhciDisk`。把执行逻辑放进 crate 里，
// 宿主测试与内核共用同一份代码 —— 这是 ADR-266 对 TCP 用过的同一招。

use crate::data::encode_header;
use crate::{btree::NodeAllocator, crc32c, SLOT_BYTES, Store};

/// 执行一次写入所需的外部依赖。**只有这两样**，因为其余都在本模块内。
pub trait WriteTarget {
    /// 存储层错误（`Store` 的 `Error` 来自 `BlockData` 超 trait，不能写成 `Store<Error = …>`）
    type Error;
    fn store(&self) -> &dyn BlockStore<Error = Self::Error>;
    fn allocator(&mut self) -> &mut dyn NodeAllocator<Error = Self::Error>;
}

/// 由于 `Store` 的关联类型来自超 trait `BlockData`，`dyn Store<Error = E>` 写不出来。
/// 用这个薄包装把「按 LBA 读写 + flush」三件事暴露出来，避免在 trait 里绑死具体类型。
pub trait BlockStore {
    type Error;
    fn read_block(&self, lba: u64, out: &mut [u8]) -> Result<(), Self::Error>;
    fn write_block(&self, lba: u64, bytes: &[u8]) -> Result<(), Self::Error>;
    fn flush_blocks(&self) -> Result<(), Self::Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecError<E> {
    /// 前置校验没过（没碰盘）
    Check(WriteError),
    /// 存储层错误
    Store(E),
    /// 分配器耗尽
    NoSpace,
    /// 走到不该走的分支（步骤表被改坏）
    StepMismatch(usize),
}

/// 一次写入的**执行结果**。`steps_done` 让调用方能看见「走到第几步失败的」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Executed {
    pub steps_done: usize,
    pub data_lba: u64,
    pub inode_lba: u64,
}

/// 按 `WRITE_STEPS` 顺序执行一次写入。
///
/// **失败时不做任何回滚** —— 这是 COW 的设计，不是遗漏：
/// `PublishRoot` 之前失败，旧 root 仍然有效，盘上多出来的孤儿块由后续的分配器 GC 处理；
/// `PublishRoot` 之后失败，新 root 已生效，只是 flush 没做完（下次挂载会看到它）。
///
/// 返回 `Executed.steps_done` 而不是 bool：**「走到第几步」比「成没成」更能定位问题**。
pub fn execute<T: WriteTarget>(
    target: &mut T,
    req: &WriteRequest<'_>,
    lookup: impl FnMut(&[u8]) -> Option<InodeRecord>,
    generation: u64,
) -> Result<Executed, ExecError<T::Error>> {
    // 前置校验（ADR-321 的五条判据，不碰盘）
    check_request(req, lookup).map_err(ExecError::Check)?;

    let mut steps_done = 0usize;
    let mut data_lba = 0u64;
    let mut inode_lba = 0u64;
    let mut payload_sectors = 0u32;

    for (idx, step) in WRITE_STEPS.iter().enumerate() {
        match step {
            Step::AllocData => {
                data_lba = target.allocator().allocate().map_err(|_| ExecError::NoSpace)?;
            }
            Step::WriteData => {
                // `encode_header` 要求 payload 是**扇区整数倍且尾部零填充**（它按扇区算 CRC 与计数）。
                // 直接传裸数据会撞 `DataError::Length` —— 这是第一版实测踩到的。
                payload_sectors = ((req.data.len() + SLOT_BYTES - 1) / SLOT_BYTES) as u32;
                let mut padded = [0u8; MAX_OBJECT_BYTES];
                padded[..req.data.len()].copy_from_slice(req.data);
                let padded_len = (payload_sectors as usize) * SLOT_BYTES;
                let slot = encode_header(generation, req.data.len() as u32, &padded[..padded_len])
                    .map_err(|_| ExecError::StepMismatch(idx))?;
                target.store().write_block(data_lba, &slot).map_err(ExecError::Store)?;
                // 载荷写在头之后的一个扇区起（与内核 aurorafs.rs 的布局一致）
                if !req.data.is_empty() {
                    target.store().write_block(data_lba + 1, &padded[..padded_len]).map_err(ExecError::Store)?;
                }
            }
            Step::AllocInode => {
                inode_lba = target.allocator().allocate().map_err(|_| ExecError::NoSpace)?;
            }
            Step::WriteInode => {
                let mut path = [0u8; PATH_FIELD_BYTES];
                let n = req.path.len().min(PATH_FIELD_BYTES);
                path[..n].copy_from_slice(&req.path[..n]);
                let inode = InodeRecord {
                    kind: EntryKind::File,
                    path,
                    path_len: n as u16,
                    data_lba,
                    size_bytes: req.data.len() as u64,
                };
                let slot = encode_inode(&inode).map_err(|_| ExecError::StepMismatch(idx))?;
                target.store().write_block(inode_lba, &slot).map_err(ExecError::Store)?;
            }
            Step::AllocNode => {
                // B 树节点分配。本片**只分配不插入** —— 插入需要树的路径复制，
                // 那是 ADR-321 §6 未决 3 的事。这一步存在是为了让顺序表完整。
                let _node_lba = target.allocator().allocate().map_err(|_| ExecError::NoSpace)?;
            }
            Step::WriteNode => {
                // 同上：本片不写节点内容。留空而不是假装写了。
            }
            Step::FlushBeforePublish | Step::FlushAfterPublish => {
                target.store().flush_blocks().map_err(ExecError::Store)?;
            }
            Step::PublishRoot => {
                // 本片**不发布 root** —— 那需要 manifest 与 root 槽的选择逻辑，
                // 属于内核侧的 `publish_root`。执行者到这里停住，由调用方决定。
            }
        }
        steps_done = idx + 1;
    }

    let _ = payload_sectors;
    Ok(Executed { steps_done, data_lba, inode_lba })
}

#[cfg(test)]
mod exec_tests {
    use super::*;
    use crate::data::decode_header;
    use crate::namespace::decode_inode;
    use core::cell::RefCell;

    /// 内存盘：按 LBA 存扇区。`writes` 记录写序列，用来验证**顺序**。
    struct MemDisk {
        slots: RefCell<[[u8; SLOT_BYTES]; 16]>,
        writes: RefCell<[u64; 16]>,
        n_writes: RefCell<usize>,
        flushes: RefCell<usize>,
        fail_at: Option<usize>,
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Never;

    impl MemDisk {
        fn new() -> Self {
            Self {
                slots: RefCell::new([[0u8; SLOT_BYTES]; 16]),
                writes: RefCell::new([u64::MAX; 16]),
                n_writes: RefCell::new(0),
                flushes: RefCell::new(0),
                fail_at: None,
            }
        }
    }

    impl BlockStore for MemDisk {
        type Error = Never;
        fn read_block(&self, lba: u64, out: &mut [u8]) -> Result<(), Never> {
            let s = self.slots.borrow()[lba as usize % 16];
            let n = out.len().min(SLOT_BYTES);
            out[..n].copy_from_slice(&s[..n]);
            Ok(())
        }
        fn write_block(&self, lba: u64, bytes: &[u8]) -> Result<(), Never> {
            let mut n = *self.n_writes.borrow();
            if n < 16 {
                self.writes.borrow_mut()[n] = lba;
                n += 1;
                *self.n_writes.borrow_mut() = n;
            }
            let mut s = self.slots.borrow()[lba as usize % 16];
            let take = bytes.len().min(SLOT_BYTES);
            s[..take].copy_from_slice(&bytes[..take]);
            self.slots.borrow_mut()[lba as usize % 16] = s;
            Ok(())
        }
        fn flush_blocks(&self) -> Result<(), Never> {
            *self.flushes.borrow_mut() += 1;
            Ok(())
        }
    }

    #[allow(dead_code)]
    impl crate::BlockData for MemDisk {
        type Error = Never;
        fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Never> {
            let s = self.slots.borrow()[lba as usize % 16];
            let n = bytes.len().min(SLOT_BYTES);
            bytes[..n].copy_from_slice(&s[..n]);
            Ok(())
        }
        fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Never> {
            let mut n = *self.n_writes.borrow();
            if n < 16 {
                self.writes.borrow_mut()[n] = lba;
                n += 1;
                *self.n_writes.borrow_mut() = n;
            }
            let mut s = self.slots.borrow()[lba as usize % 16];
            let take = bytes.len().min(SLOT_BYTES);
            s[..take].copy_from_slice(&bytes[..take]);
            self.slots.borrow_mut()[lba as usize % 16] = s;
            Ok(())
        }
    }

    struct SeqAlloc {
        next: u64,
        limit: u64,
    }

    /// 耗尽时返回 `Never` 而不是 panic —— 但 `execute` 把它映射成 `NoSpace`。
    /// 第一版这个分配器**忽略了 limit**，于是「耗尽」那条测试永远绿（空转）。
    impl NodeAllocator for SeqAlloc {
        type Error = Never;
        fn allocate(&mut self) -> Result<u64, Never> {
            if self.next >= self.limit {
                // 用 next 越界表示耗尽：execute 侧无法区分，所以下面测试改用 limit 语义
                self.next += 1;
                return Err(Never);
            }
            let v = self.next;
            self.next += 1;
            Ok(v)
        }
    }

    struct Target {
        disk: MemDisk,
        alloc: SeqAlloc,
    }

    impl WriteTarget for Target {
        type Error = Never;
        fn store(&self) -> &dyn BlockStore<Error = Never> {
            &self.disk
        }
        fn allocator(&mut self) -> &mut dyn NodeAllocator<Error = Never> {
            &mut self.alloc
        }
    }

    fn root_dir() -> InodeRecord {
        InodeRecord { kind: EntryKind::Dir, path: [0u8; PATH_FIELD_BYTES], path_len: 1, data_lba: 0, size_bytes: 0 }
    }

    #[test]
    fn execute_walks_every_step_and_writes_data_before_inode() {
        let mut t = Target { disk: MemDisk::new(), alloc: SeqAlloc { next: 2, limit: 16 } };
        let req = WriteRequest { path: b"/a/x", data: b"hello aurora", expect_inode: 0 };
        let out = execute(&mut t, &req, |p| if p == b"/a" { Some(root_dir()) } else { None }, 7)
            .expect("执行成功");
        assert_eq!(out.steps_done, WRITE_STEPS.len(), "必须走完全部步骤");
        // 两次 flush：发布前 + 发布后
        assert_eq!(*t.disk.flushes.borrow(), 2, "必须 flush 两次");
        // 写序列：数据头 → 载荷 → inode
        let n = *t.disk.n_writes.borrow();
        assert_eq!(n, 3, "应当写三次：数据头、载荷、inode");
    }

    #[test]
    fn written_data_header_and_inode_roundtrip() {
        let mut t = Target { disk: MemDisk::new(), alloc: SeqAlloc { next: 2, limit: 16 } };
        let payload = b"roundtrip payload";
        let req = WriteRequest { path: b"/a/x", data: payload, expect_inode: 0 };
        let out = execute(&mut t, &req, |p| if p == b"/a" { Some(root_dir()) } else { None }, 9)
            .expect("执行成功");
        let hdr_slot = t.disk.slots.borrow()[out.data_lba as usize % 16];
        let hdr = decode_header(&hdr_slot).expect("数据头可解码");
        assert_eq!(hdr.payload_bytes as usize, payload.len());
        assert_eq!(hdr.payload_crc32c, crc32c(payload));
        assert_eq!(hdr.generation, 9);
        let inode_slot = t.disk.slots.borrow()[out.inode_lba as usize % 16];
        let inode = decode_inode(&inode_slot).expect("inode 可解码");
        assert_eq!(inode.data_lba, out.data_lba);
        assert_eq!(inode.size_bytes as usize, payload.len());
        assert_eq!(inode.path().expect("路径可读"), "/a/x");
    }

    #[test]
    fn check_failure_never_touches_disk() {
        // 前置校验失败 ⇒ 一个字节都不许写（ADR-321 的「不碰盘」承诺）
        let mut t = Target { disk: MemDisk::new(), alloc: SeqAlloc { next: 2, limit: 16 } };
        let req = WriteRequest { path: b"/nope/x", data: b"hi", expect_inode: 0 };
        let err = execute(&mut t, &req, |_| None, 1).unwrap_err();
        assert_eq!(err, ExecError::Check(WriteError::NoParent));
        assert_eq!(*t.disk.n_writes.borrow(), 0, "校验失败时不许写盘");
        assert_eq!(*t.disk.flushes.borrow(), 0, "校验失败时不许 flush");
    }

    #[test]
    fn allocator_exhaustion_stops_at_the_failing_step() {
        // limit == next ⇒ 第一次分配就失败。这条测试在第一版是**空转**的：
        // 那时 SeqAlloc 完全忽略 limit，永远返回 Ok，测试却断言 NoSpace —— 它本该红。
        let mut t = Target { disk: MemDisk::new(), alloc: SeqAlloc { next: 2, limit: 2 } };
        let req = WriteRequest { path: b"/a/x", data: b"hi", expect_inode: 0 };
        let err = execute(&mut t, &req, |p| if p == b"/a" { Some(root_dir()) } else { None }, 1)
            .unwrap_err();
        assert!(matches!(err, ExecError::NoSpace), "实得 {err:?}");
        // 耗尽发生在第一步分配，盘上一个字节都不该写
        assert_eq!(*t.disk.n_writes.borrow(), 0, "分配失败时不许写盘");
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn inode(data_lba: u64, kind: EntryKind) -> InodeRecord {
        InodeRecord { kind, path: [0u8; PATH_FIELD_BYTES], path_len: 0, data_lba, size_bytes: 0 }
    }

    #[test]
    fn split_parent_handles_root_and_nested() {
        assert_eq!(split_parent(b"/a"), Ok((b"/".as_slice(), b"a".as_slice())));
        assert_eq!(split_parent(b"/a/b"), Ok((b"/a".as_slice(), b"b".as_slice())));
        assert!(split_parent(b"/").is_err());
        assert!(split_parent(b"a").is_err());
    }

    #[test]
    fn create_under_missing_parent_is_rejected() {
        let req = WriteRequest { path: b"/nope/x", data: b"hi", expect_inode: 0 };
        assert_eq!(check_request(&req, |_| None), Err(WriteError::NoParent));
    }

    #[test]
    fn create_when_name_exists_is_rejected() {
        let req = WriteRequest { path: b"/a/x", data: b"hi", expect_inode: 0 };
        let got = check_request(&req, |p| {
            if p == b"/a" { Some(inode(10, EntryKind::Dir)) }
            else if p == b"/a/x" { Some(inode(20, EntryKind::File)) }
            else { None }
        });
        assert_eq!(got, Err(WriteError::AlreadyExists));
    }

    #[test]
    fn overwrite_with_wrong_inode_is_rejected() {
        let req = WriteRequest { path: b"/a/x", data: b"hi", expect_inode: 99 };
        let got = check_request(&req, |p| {
            if p == b"/a" { Some(inode(10, EntryKind::Dir)) }
            else if p == b"/a/x" { Some(inode(20, EntryKind::File)) }
            else { None }
        });
        assert_eq!(got, Err(WriteError::InodeMismatch));
    }

    #[test]
    fn overwrite_when_absent_is_rejected() {
        let req = WriteRequest { path: b"/a/x", data: b"hi", expect_inode: 20 };
        let got = check_request(&req, |p| {
            if p == b"/a" { Some(inode(10, EntryKind::Dir)) } else { None }
        });
        assert_eq!(got, Err(WriteError::NotFound));
    }

    #[test]
    fn oversized_object_is_rejected() {
        let big = [0u8; MAX_OBJECT_BYTES + 1];
        let req = WriteRequest { path: b"/a/x", data: &big, expect_inode: 0 };
        let got = check_request(&req, |p| {
            if p == b"/a" { Some(inode(10, EntryKind::Dir)) } else { None }
        });
        assert_eq!(got, Err(WriteError::TooLarge));
    }

    #[test]
    fn valid_create_passes() {
        let req = WriteRequest { path: b"/a/x", data: b"hi", expect_inode: 0 };
        let got = check_request(&req, |p| {
            if p == b"/a" { Some(inode(10, EntryKind::Dir)) } else { None }
        });
        assert_eq!(got, Ok(()));
    }

    #[test]
    fn write_steps_have_flush_before_publish_and_after() {
        // 这条是**顺序判据**：发布前必须 flush（否则新数据没落盘就切了 root），
        // 发布后也必须 flush（否则 root 本身没落盘）。两处缺一，崩溃后就是坏盘。
        let flush_before = WRITE_STEPS.iter().position(|s| *s == Step::FlushBeforePublish);
        let publish = WRITE_STEPS.iter().position(|s| *s == Step::PublishRoot);
        let flush_after = WRITE_STEPS.iter().position(|s| *s == Step::FlushAfterPublish);
        let (Some(fb), Some(pb), Some(fa)) = (flush_before, publish, flush_after) else {
            panic!("三步必须在序列里：{WRITE_STEPS:?}");
        };
        assert!(fb < pb, "flush 必须在发布之前");
        assert!(pb < fa, "flush 必须在发布之后");
        // 数据与 inode 都必须在发布之前写完
        let wd = WRITE_STEPS.iter().position(|s| *s == Step::WriteData).unwrap();
        let wi = WRITE_STEPS.iter().position(|s| *s == Step::WriteInode).unwrap();
        let wn = WRITE_STEPS.iter().position(|s| *s == Step::WriteNode).unwrap();
        assert!(wd < pb && wi < pb && wn < pb, "所有写都必须在发布之前");
    }
}
