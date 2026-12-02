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

use crate::namespace::{path_hash, validate_path, EntryKind, InodeRecord, PathError, PATH_FIELD_BYTES};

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
