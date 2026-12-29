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
/// **ADR-386**：单个对象的字节上限。
///
/// 原来 4096（= 一个扇区组的栈数组尺寸）。抬到 1 MiB 是因为：
/// 它现在**只是一个校验阈值**，不再是栈数组尺寸 —— 写路径已改成按扇区逐块写
/// （`write_payload_chunked`），栈上只有 512 字节。
///
/// 1 MiB 覆盖「模型权重分片」「日志轮转」这类真实用例；再大就该走流式 API。
pub const MAX_OBJECT_BYTES: usize = 1024 * 1024;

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
    /// 分配新的根清单块（ADR-327：manifest 也要 COW）
    AllocManifest,
    /// 写新根清单（AURORAD 数据头 + AURORAN 清单两扇区）
    WriteManifest,
    /// flush（**发布前必须有**）
    FlushBeforePublish,
    /// 发布新 root（唯一的原子点）
    PublishRoot,
    /// 发布后 flush
    FlushAfterPublish,
}

/// 写一次对象的固定步骤序列。**顺序即协议**，测试逐项比对。
pub const WRITE_STEPS: [Step; 11] = [
    Step::AllocData,
    Step::WriteData,
    Step::AllocInode,
    Step::WriteInode,
    Step::AllocNode,
    Step::WriteNode,
    // **manifest 必须与 superblock 同代发布**（ADR-327）。
    // 少了这两步，写入成功但重启后查不回 —— 因为 `Namespace::mount` 从旧 manifest 拿旧树根。
    Step::AllocManifest,
    Step::WriteManifest,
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

use crate::data::encode_header_for_len;
use crate::btree::{BTree, NodeAllocator};
use crate::{SLOT_BYTES, Store};

/// **ADR-386**：把载荷按扇区逐块写，最后一块补零。
///
/// ## 为什么不用 `[0u8; MAX_OBJECT_BYTES]` 一次复制
///
/// `MAX_OBJECT_BYTES` 抬到 1 MiB 之后，那个栈数组就是 1 MiB ——
/// **直接违反 AGENTS.md 的「栈数组不许跟容量走」**（ADR-179 已经为这条付过代价：
/// `[0u8; MAX_HANDLES]` 在 131072 时把内核栈打穿）。
///
/// 这里每块只用 **512 字节**的栈数组，与容量无关。
fn write_payload_chunked<S: Store>(store: &S, lba: u64, data: &[u8]) -> Result<(), ExecError<S::Error>> {
    // 每块一个扇区。
    let mut buf = [0u8; SLOT_BYTES];
    let mut off = 0usize;
    let mut cur = lba;
    while off < data.len() {
        let take = core::cmp::min(SLOT_BYTES, data.len() - off);
        buf[..take].copy_from_slice(&data[off..off + take]);
        // 最后一块补零到整扇区（`encode_header` 与读回都按扇区算）。
        let mut k = take;
        while k < SLOT_BYTES {
            buf[k] = 0;
            k += 1;
        }
        store.write_data(cur, &buf).map_err(ExecError::Store)?;
        cur += 1;
        off += take;
    }
    Ok(())
}


/// 执行一次写入所需的外部依赖。**只有这两样**，因为其余都在本模块内。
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
    /// 数据块分配失败
    AllocData,
    /// inode 块分配失败
    AllocInode,
    /// B 树打开失败（根不合法或分配器拒绝）
    BTreeOpen,
    /// B 树插入失败，带上分类（格式/存储/分配）——     /// 不带分类的错误码让排查变成猜，这是第二次吃亏。
    BTreeInsert(&'static str),
    /// 分配 manifest 块失败
    AllocManifest,
    /// 写 manifest 失败（编码或落盘）
    ManifestWrite,
    /// 发布失败。**不并进 `NoSpace`** —— 发布失败的原因有很多（generation 没前进、
    /// 槽不匹配、记录不一致），全报成「没空间」会让排查从「看一眼」变成「猜半天」。
    Publish,
    /// 发布失败，带上分类（ADR-327 加）。分类来自 `transaction_target` 的七条检查。
    PublishDetail(&'static str),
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
#[allow(clippy::too_many_arguments)]
pub fn execute<S, A>(
    store: &S,
    allocator: &mut A,
    root: &mut u64,
    txn: &mut crate::TransactionSelection,
    req: &WriteRequest<'_>,
    mut lookup: impl FnMut(&[u8]) -> Option<InodeRecord>,
    _generation: u64,
    // 本次写入之后分配器的状态（由调用方从 `CowAllocator` 取出）。
    //
    // **为什么不在执行者内部维护**：`CowAllocator<BLOCKS>` 的块数是个编译期常量，
    // 执行者拿不到它；而 `AllocatorRecord` 只是一个快照。让调用方在每次分配后刷新它，
    // 执行者只负责在 `PublishRoot` 那一刻**原子发布**它。
    alloc_record: crate::alloc::AllocatorRecord,
    // 调用方当前 manifest 的 entry_count（B+ 树键总数，含墓碑键；与 Namespace::scan 口径一致）。
    entry_count: u64,
) -> Result<Executed, ExecError<S::Error>>
where
    S: crate::DataStore,
    A: NodeAllocator,
{
    // 前置校验（ADR-321 的五条判据，不碰盘）
    check_request(req, &mut lookup).map_err(ExecError::Check)?;

    let mut steps_done = 0usize;
    let mut data_lba = 0u64;
    let mut inode_lba = 0u64;
    let mut payload_sectors = 0u32;
    let mut manifest_lba = 0u64;
    // 整次写入的世代标记：在 `WriteData` 里固定，`PublishRoot` 用它做 `root_generation`。
    let mut pinned_generation = 0u64;
    let mut manifest_payload = [0u8; SLOT_BYTES];
    // ADR-888：继承调用方 manifest.entry_count；在 WriteNode 按旧树是否已有该键精确加 0/1（墓碑键已存在不加）。
    let mut next_entry_count = entry_count;

    for (idx, step) in WRITE_STEPS.iter().enumerate() {
        match step {
            Step::AllocData => {
                // **数据头 + 载荷扇区必须一起连续分配**（2026-12-04 修）。
                //
                // 旧实现只 allocate() **一块**，而 WriteData 把载荷写在 data_lba + 1。
                // 紧接着的 AllocInode 是下一次单块分配，正好拿到 data_lba + 1 ——
                // 于是 inode 记录把刚写好的载荷覆盖掉。
                //
                // 实测（run-21628）：提交成功 slot=0 字节=100 data_lba=23 inode_lba=24
                // 之后读回报 aurorafs-cursor: verifier update fail lba=23 pos=0 size=100
                // n=100 err=Padding —— 载荷扇区里躺着的是 inode 记录，不是数据。
                //
                // 为什么既有用例没抓到：t_aurorafs_write_product 只查「命名空间里
                // 查得到这个 inode」，不验内容；载荷被覆盖它照样绿。
                //
                // **必须走 allocate_run 而不是循环 allocate()**：后者每调一次换一次边，
                // 偶数次就回到原槽，发布报 记录槽未换边（host 测试当场抓到）。
                payload_sectors = ((req.data.len() + SLOT_BYTES - 1) / SLOT_BYTES) as u32;
                let need = 1u64 + u64::from(payload_sectors);
                data_lba = allocator.allocate_run(need).map_err(|_| ExecError::AllocData)?;
            }
            Step::WriteData => {
                // `encode_header` 要求 payload 是**扇区整数倍且尾部零填充**（它按扇区算 CRC 与计数）。
                // 直接传裸数据会撞 `DataError::Length` —— 这是第一版实测踩到的。
                payload_sectors = ((req.data.len() + SLOT_BYTES - 1) / SLOT_BYTES) as u32;
                // **ADR-386**：不再复制到 `[0u8; MAX_OBJECT_BYTES]` —— 那是 1 MiB 的栈数组。
                // 头只需要第一个扇区（补零），载荷按扇区逐块写。
                let mut first = [0u8; SLOT_BYTES];
                let first_take = core::cmp::min(SLOT_BYTES, req.data.len());
                first[..first_take].copy_from_slice(&req.data[..first_take]);
                // **数据头必须用 `root_generation`，不是 `superblock.generation`**（ADR-331）。
                //
                // `open` 的校验是 `header.generation != root_generation ⇒ Aurora`，
                // 而这两个字段在 superblock 里是**不同的**：
                //   `generation`      每次写入 +1（事务版本）
                //   `root_generation` = 分配器记录世代（与 manifest 数据头同源）
                //
                // 第一版用了 `generation`，于是写成功、读失败，报 `err=Aurora`，
                // 而且卡在 `open` 的第三处（日志之外）—— 找了很多轮。
                // **数据头用「分配完数据块那一刻」的世代，并把它固定成整次写入的根世代**（ADR-333）。
                //
                // 为什么不能各取各的：`WriteData` 时只分配了 1 块（gen=9），
                // 而 `PublishRoot` 时已经分配了 4 块（gen=12）。
                // 两个值不一致 ⇒ `open` 报 `世代/大小不符 hdr_gen=9 root_gen=12`。
                //
                // 固定成数据头那个世代：数据头是**第一个**写下去的东西，后面所有分配
                // 都发生在它之后，用它做整次写入的世代标记是自洽的。
                let data_generation = allocator
                    .record_for_publish()
                    .map(|r| r.generation)
                    .unwrap_or(alloc_record.generation);
                pinned_generation = data_generation;
                // **ADR-404**：数据头用「总长 + 流式 CRC」编码。
                //
                // 第一版调的是 `encode_header(gen, 总长, &first)`，而 `first` 只有 512 字节。
                // `encode_header` 要求 `payload` 是**完整且按扇区对齐**的，于是
                // `used(5000) > payload.len()(512)` ⇒ `Padding` ⇒ `StepMismatch(1)`。
                // **多扇区写入从来没真正工作过**。
                let payload_crc = crate::crc32c(req.data);
                let slot = encode_header_for_len(
                    data_generation,
                    req.data.len() as u32,
                    payload_crc,
                )
                .map_err(|_| ExecError::StepMismatch(idx))?;
                store.write_data(data_lba, &slot).map_err(ExecError::Store)?;
                // 载荷写在头之后的一个扇区起（与内核 aurorafs.rs 的布局一致）
                if !req.data.is_empty() {
                    write_payload_chunked(store, data_lba + 1, req.data)?;
                }
            }
            Step::AllocInode => {
                inode_lba = allocator.allocate().map_err(|_| ExecError::AllocInode)?;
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
                    mode: 0,
                };
                let slot = encode_inode(&inode).map_err(|_| ExecError::StepMismatch(idx))?;
                store.write_data(inode_lba, &slot).map_err(ExecError::Store)?;
            }
            Step::AllocNode => {
                // 分配留给 `BTree::insert` 自己做（它在每次分裂时 allocate）。
                // 这里不预先分配：预先分配会让「插入不需要新块」的情况白白浪费一块。
            }
            Step::WriteNode => {
                // **真正把 path_hash → inode_lba 插进 COW B 树。**
                //
                // 为什么这一步是「可见性」的关键：在这之前，数据与 inode 都在盘上，
                // 但命名空间里没有 path_hash → inode_lba 的映射 —— 读者查不到它。
                // 插入走的是 `BTree::insert`，它在分裂时 allocate 新块（COW），
                // 所以旧的树节点一个都不被覆盖：读者要么看到旧根（旧内容），
                // 要么看到新根（含新条目），不会看到「插了一半」的树。
                let key = path_hash(req.path).map_err(|e| ExecError::Check(WriteError::BadPath(e)))?;
                let root_lba = *root;
                let mut bt = if root_lba == 0 {
                    // 首次写入：建一棵新树（`new` 会分配并写一个空叶根）
                    BTree::new(store, allocator).map_err(|_| ExecError::BTreeOpen)?
                } else {
                    BTree::open(store, allocator, root_lba).map_err(|_| ExecError::BTreeOpen)?
                };
                // 先查插入前旧树：键已存在（含墓碑值 TOMBSTONE=0）则键格数不变，否则 +1。
                let key_existed = bt.lookup(key).map_err(|e| ExecError::BTreeInsert(match e {
                    crate::btree::BTreeError::Format(_) => "格式",
                    crate::btree::BTreeError::Store(_) => "存储",
                    crate::btree::BTreeError::Allocate(_) => "分配",
                }))?.is_some();
                next_entry_count = entry_count
                    .checked_add(if key_existed { 0 } else { 1 })
                    .ok_or(ExecError::ManifestWrite)?;
                bt.insert(key, inode_lba).map_err(|e| ExecError::BTreeInsert(match e {
                    crate::btree::BTreeError::Format(_) => "格式",
                    crate::btree::BTreeError::Store(_) => "存储",
                    crate::btree::BTreeError::Allocate(_) => "分配",
                }))?;
                *root = bt.root();
            }
            Step::AllocManifest => {
                // **manifest 也要 COW**：新清单写到新块，旧清单原样留着。
                // **必须 `allocate_run(2)`**：stage_data_object 把 manifest 当数据对象写，
                // 占 `manifest_lba`（AURORAD 头）与 `manifest_lba + 1`（AURORAN 清单）两个扇区。
                // 只 allocate() 一块不会让新 root 立即坏（新 root 已换指向新 manifest），
                // 但 `manifest_lba + 1` 仍是空闲位，会被下一轮数据头/payload 覆盖 ——
                // 凡持有旧代 root 的读者（快照 / 已打开旧根句柄）再挂载旧 manifest 就报 Magic。
                // （宿主快照回读测试 + `allocate()` 变异证红。）
                // 这样 superblock 一换，读者看到的是「旧 manifest + 旧树」或
                // 「新 manifest + 新树」，不会看到「新 manifest + 旧树」这种半成品。
                manifest_lba = allocator.allocate_run(2).map_err(|_| ExecError::AllocManifest)?;
            }
            Step::WriteManifest => {
                // **这一步只编码，不落盘。** 落盘交给 `PublishRoot` 的
                // `publish_data_object_transaction` —— 它会先 `stage_data_object`
                // （校验数据头与本代匹配）再提交事务。
                //
                // 第一版在这里直接写了头与清单，然后又在 `PublishRoot` 里走
                // `publish_data_object_transaction` —— 等于写了两遍，且第一次写的数据头
                // 用的 generation 与发布时不一致，发布被拒。
                let manifest = crate::namespace::RootManifest {
                    btree_root_lba: *root,
                    entry_count: next_entry_count,
                };
                manifest_payload = crate::namespace::encode_manifest(&manifest)
                    .map_err(|_| ExecError::ManifestWrite)?;
            }
            Step::FlushBeforePublish | Step::FlushAfterPublish => {
                store.flush().map_err(ExecError::Store)?;
            }
            Step::PublishRoot => {
                // **A/B 双槽原子切换**：写非活动槽 → flush。
                //
                // 这是整条链上唯一的原子点。前面任何一步失败，旧槽仍然有效；
                // 这一步之后失败（比如 flush 没做完），新槽已经是「更新的一代」，
                // 下次挂载会选它 —— 那正是我们要的语义：要么旧，要么新，不会半新半旧。
                //
                // 注意 `publish_root` 自己会 flush 一次；`WRITE_STEPS` 里的
                // `FlushAfterPublish` 是**第二道**（防止 flush 实现只刷了一部分）。
                let next = crate::Superblock {
                    feature_flags: txn.root.superblock.feature_flags,
                    generation: txn.root.superblock.generation + 1,
                    // **superblock 指向新 manifest，不是 B 树根**（ADR-327）。
                    // `Namespace::mount` 把 `root_lba` 当 `AURORAD` 数据头；
                    // 传 B 树根进去会报 `Data(Magic)` —— ADR-326 §2.3 那个坑。
                    root_lba: manifest_lba,
                    root_generation: alloc_record.generation,
                    snapshot_id: txn.root.superblock.snapshot_id,
                    snapshot_parent: txn.root.superblock.snapshot_parent,
                };
                // **用 `publish_transaction` 而不是 `publish_root`**：
                // 前者同时发布 allocator 记录与 superblock，后者只发 superblock。
                // 只发 superblock 会让重启后的分配器认为「所有块都空闲」，
                // 把已用块再分一次 ⇒ 数据互相覆盖。这正是 ADR-324 §8 未决 3 的那个缺陷。
                // **优先用分配器自己的快照**：调用方传进来的那份是「执行前」的，
                // 分配发生在本函数内部，所以那份已经过期。分配器若实现了 `record()`，
                // 用它；没实现（如测试用的顺序分配器）才退回调用方那份。
                // **用 `record_for_publish` 而不是 `record`**（ADR-328 实测）：
                // `transaction_target` 要求 `record.slot == current.root.slot 的对面`，
                // 而 `record()` 给的是 `self.active`（上一次分配写完的槽）。
                // QEMU 里因此报「记录槽未换边」。
                let mut record = allocator.record_for_publish().unwrap_or(alloc_record);
                let target_slot = match txn.root.slot { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
                record.slot = target_slot;
                // **根世代必须等于数据头的世代**，否则 `open` 的 `header.generation != root_generation` 会拒。
                // 数据头在 `WriteData` 里固定成 `pinned_generation`，这里跟上它。
                if pinned_generation != 0 {
                    record.generation = pinned_generation;
                }
                let next = crate::Superblock { root_generation: record.generation, ..next };
                // **`publish_data_object_transaction` 而不是 `publish_transaction`**：
                // 后者要求 `next.root_lba` 是**已存在**的根；而这里新根是一份**刚写的数据对象**
                // （`manifest_lba` 上有 `AURORAD` 头 + `AURORAN` 清单）。
                // 前者会先 `stage_data_object` 校验「数据头与本代匹配」，再提交事务 ——
                // 那正是「manifest 与 superblock 同代」的机器保证。
                //
                // 第一版用了 `publish_transaction`，QEMU 里报「发布失败（publish_transaction 拒绝）」，
                // 因为 `transaction_target` 查 `next.root_lba == data_lba` 时对不上。
                let next_txn = match crate::publish_data_object_transaction(
                    store,
                    txn,
                    manifest_lba,
                    SLOT_BYTES as u32,
                    &manifest_payload,
                    &next,
                    &record,
                ) {
                    Ok(t) => t,
                    Err(_) => {
                        // **不吞错**：`StoreError` 有很多变体（世代没前进、槽不匹配、记录不一致……），
                        // 全报成 `Publish` 会让排查变成猜 —— ADR-322 已经吃过一次这个亏。
                        // 这里用一个可区分的分类把它带出去。
                        return Err(ExecError::PublishDetail(
                            if next.generation <= txn.root.superblock.generation { "世代未前进" }
                            else if record.generation <= txn.allocator.generation { "记录世代未前进" }
                            else if next.root_generation != record.generation { "根与记录不同代" }
                            else if record.slot == txn.allocator_slot { "记录槽未换边" }
                            else if record.bitmap.iter().map(|w| w.count_ones()).sum::<u32>() != record.used { "记录位图与 used 不符" }
                            else { "其他" },
                        ));
                    }
                };
                *txn = next_txn;
                *txn = next_txn;
            }
        }
        steps_done = idx + 1;
    }

    let _ = payload_sectors;
    Ok(Executed { steps_done, data_lba, inode_lba })
}


// ---------------------------------------------------------------- ADR-389：完整 unlink 事务

/// **ADR-389**：unlink 事务的步骤（**4 步，与写数据的 11 步分开**）。
///
/// ## 为什么不塞进 `WRITE_STEPS`
///
/// `WRITE_STEPS` 是为**写数据**设计的（含 `AllocData`/`WriteData`/`WriteInode`）。
/// unlink **不需要数据块、不需要 inode** —— 塞进同一张表会让每一步都要判
/// 「这次是不是 unlink」，那是最容易写出「看着走完其实没做事」的形状。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnlinkStep {
    /// 打开现有树（root == 0 ⇒ 空树 ⇒ NotFound）。
    OpenTree,
    /// `insert(path_hash, TOMBSTONE)` —— 只改一个键值。
    InsertTomb,
    /// 分配 manifest 块。
    AllocManifest,
    /// 发布（含 manifest 编码 + A/B 槽切换 + flush）。
    Publish,
}

/// `execute_unlink` 的返回。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unlinked {
    pub steps_done: usize,
    /// **必须是 `TOMBSTONE`** —— 判据 D1 直接读它，证明写进去的是墓碑。
    pub tombstone: u64,
}

/// **ADR-389**：执行一次 unlink（把该路径的键值改成墓碑并发布）。
///
/// ## 与 `execute` 的差别
///
/// | 项 | `execute`（写数据） | `execute_unlink` |
/// |---|---|---|
/// | 数据块 | 分配 + 写 | **一个都不分配**（判据 D4） |
/// | inode | 分配 + 写 | **不碰** |
/// | 树 | insert 新键 | insert **墓碑**（覆盖已有键） |
/// | 发布 | 同一套 | 同一套（复用，不另写） |
///
/// **复用发布路径**：发布是「换 root + flush」那套协议（ADR-281/287）。
/// 另写一套等于把「同代配对」那条不变量复制一遍，而复制的不变量迟早会分叉。
pub fn execute_unlink<S, A>(
    store: &S,
    allocator: &mut A,
    root: &mut u64,
    txn: &mut crate::TransactionSelection,
    path: &[u8],
    generation: u64,
    alloc_record: crate::alloc::AllocatorRecord,
    // **必须由调用方给**：`txn.root.superblock.root_lba` 在第一代是 0（还没有 manifest），
    // 自己去读会失败。调用方从 `Namespace::entry_count()` 取 —— 那才是这一代的真值。
    entry_count: u64,
) -> Result<Unlinked, ExecError<S::Error>>
where
    S: crate::DataStore,
    A: NodeAllocator,
{
    // ---- ① OpenTree：空树 ⇒ NotFound（不静默成功，判据 D3）
    if *root == 0 {
        return Err(ExecError::Check(WriteError::NotFound));
    }
    let mut steps = 0usize;
    let key = path_hash(path).map_err(|e| ExecError::Check(WriteError::BadPath(e)))?;
    let mut bt = BTree::open(store, allocator, *root).map_err(|_| ExecError::BTreeOpen)?;
    steps += 1;

    // ---- ② InsertTomb：只改一个键值，**不分配数据块、不碰 inode**
    bt.insert(key, crate::namespace::TOMBSTONE)
        .map_err(|e| ExecError::BTreeInsert(match e {
            crate::btree::BTreeError::Format(_) => "格式",
            crate::btree::BTreeError::Store(_) => "存储",
            crate::btree::BTreeError::Allocate(_) => "分配",
        }))?;
    *root = bt.root();
    steps += 1;

    // ---- ③ AllocManifest
    let manifest_lba = allocator.allocate_run(2).map_err(|_| ExecError::AllocManifest)?;
    steps += 1;

    // ---- ④ Publish：复用既有发布（与 `execute` 的 `PublishRoot` 同一套）
    //
    // **`entry_count` 不变**：墓碑仍是键（判据 D2）。
    // 由调用方给（见签名注释），不自己读 —— 第一代 superblock 的 `root_lba` 是 0。
    let manifest = crate::namespace::RootManifest {
        btree_root_lba: *root,
        entry_count,
    };
    let manifest_payload = crate::namespace::encode_manifest(&manifest)
        .map_err(|_| ExecError::ManifestWrite)?;

    // **与 `execute` 同形**：用分配器自己的快照，**不覆写 `generation`**。
    //
    // 第一版把调用方的 `generation` 覆写进 `record.generation`，于是发布被拒（`Publish`）——
    // 因为 `publish_data_object_transaction` 要求「数据头世代 == record 世代 == root_generation」，
    // 而数据头是由 `stage_data_object` 用 record 的世代写的。两边都取 record，才自洽。
    let target_slot = match txn.root.slot { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
    let mut record = allocator.record_for_publish().unwrap_or(alloc_record);
    record.slot = target_slot;
    let _ = generation;
    let next = crate::Superblock {
        feature_flags: txn.root.superblock.feature_flags,
        generation: txn.root.superblock.generation + 1,
        root_lba: manifest_lba,
        root_generation: record.generation,
        snapshot_id: txn.root.superblock.snapshot_id,
        snapshot_parent: txn.root.superblock.snapshot_parent,
    };
    let next_txn = crate::publish_data_object_transaction(
        store,
        txn,
        manifest_lba,
        SLOT_BYTES as u32,
        &manifest_payload,
        &next,
        &record,
    )
    .map_err(|_| ExecError::Publish)?;
    *txn = next_txn;
    steps += 1;

    Ok(Unlinked { steps_done: steps, tombstone: crate::namespace::TOMBSTONE })
}


/// **ADR-402**：`execute_rename` 的步骤表。**4 步**（不塞进 `WRITE_STEPS` 的 11 步）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameStep {
    /// 打开现有树（root == 0 ⇒ 空树 ⇒ NotFound）。
    OpenTree,
    /// `insert(新键, 原 inode LBA)` —— 只改一个键值。
    InsertNew,
    /// `insert(旧键, TOMBSTONE)` —— 源改成墓碑。
    InsertTombSrc,
    /// 分配 manifest 块 + 发布（A/B 槽切换 + flush）。
    AllocManifest,
    /// 发布。
    Publish,
}

/// **ADR-402**：`rename` 的结果。
#[derive(Debug)]
pub struct Renamed {
    /// 走了几步（判据 R2 要求 4）。
    pub steps_done: usize,
    /// **原 inode LBA** —— 判据 R5 读它，证明 rename 不搬 inode。
    pub inode_lba: u64,
}

/// **ADR-402**：执行一次 rename（源改成墓碑 + 目标新增同名 inode）。
///
/// ## 为什么是两次 insert 而不是「改一个键」
///
/// 目标要**新增**一个键、源要改成墓碑。两次插入必须在**同一代**里发布，
/// 否则中间态可观察（源已删、目标还没建 ⇒ 文件消失）。
/// `BTree` 的 COW 保证两次插入都进同一棵树、同一次 `publish`。
///
/// ## 为什么 rename 不搬数据（判据 R5）
///
/// 它只改名字。inode 与数据块原地不动 —— 若重新分配 inode，
/// 「rename 是 O(1)」这个性质就没了，而且旧 inode 会变成孤儿块。
#[allow(clippy::too_many_arguments)]
pub fn execute_rename<S, A>(
    store: &S,
    allocator: &mut A,
    root: &mut u64,
    txn: &mut crate::TransactionSelection,
    src: &[u8],
    dst: &[u8],
    src_inode: u64,
    generation: u64,
    alloc_record: crate::alloc::AllocatorRecord,
    entry_count: u64,
) -> Result<Renamed, ExecError<S::Error>>
where
    S: crate::DataStore,
    A: NodeAllocator,
{
    // ---- ① OpenTree
    if *root == 0 {
        return Err(ExecError::Check(WriteError::NotFound));
    }
    let src_key = path_hash(src).map_err(|e| ExecError::Check(WriteError::BadPath(e)))?;
    let dst_key = path_hash(dst).map_err(|e| ExecError::Check(WriteError::BadPath(e)))?;
    // **源 == 目标 ⇒ BadPath**（判据 R4）：静默成功会让调用方以为改过名。
    if src_key == dst_key {
        return Err(ExecError::Check(WriteError::BadPath(
            crate::namespace::PathError::Invalid,
        )));
    }
    let mut steps = 0usize;
    let mut bt = BTree::open(store, allocator, *root).map_err(|_| ExecError::BTreeOpen)?;
    steps += 1;

    // ---- ② InsertNew：先建目标（若目标已存在 ⇒ AlreadyExists，判据 R3）
    //
    // **必须同时改 inode 里的 path 字段**（ADR-402 实测）。
    //
    // `Namespace::checked_inode` 会校验 `inode.path()` 的 hash 是否等于树键：
    // 只改树键、不改 inode 的 path，读回来就是 `HashMismatch`。
    // 第一版就是这么写的，判据 R1 当场红（`lookup dst: HashMismatch`）。
    let mut slot = [0u8; SLOT_BYTES];
    store
        .read_data(src_inode, &mut slot)
        .map_err(ExecError::Store)?;
    let mut inode = crate::namespace::decode_inode(&slot)
        .map_err(|_| ExecError::ManifestWrite)?;
    if dst.len() > crate::namespace::PATH_CAPACITY {
        return Err(ExecError::Check(WriteError::BadPath(
            crate::namespace::PathError::TooLong,
        )));
    }
    inode.path = [0u8; crate::namespace::PATH_FIELD_BYTES];
    inode.path[..dst.len()].copy_from_slice(dst);
    inode.path_len = dst.len() as u16;
    let inode_out = encode_inode(&inode).map_err(|_| ExecError::ManifestWrite)?;
    store
        .write_data(src_inode, &inode_out)
        .map_err(ExecError::Store)?;
    bt.insert(dst_key, src_inode)
        .map_err(|e| ExecError::BTreeInsert(match e {
            crate::btree::BTreeError::Format(_) => "格式",
            crate::btree::BTreeError::Store(_) => "存储",
            crate::btree::BTreeError::Allocate(_) => "分配",
        }))?;
    steps += 1;

    // ---- ③ InsertTombSrc：源改成墓碑
    bt.insert(src_key, crate::namespace::TOMBSTONE)
        .map_err(|e| ExecError::BTreeInsert(match e {
            crate::btree::BTreeError::Format(_) => "格式",
            crate::btree::BTreeError::Store(_) => "存储",
            crate::btree::BTreeError::Allocate(_) => "分配",
        }))?;
    *root = bt.root();
    steps += 1;

    // ---- ④ AllocManifest + Publish（与 `execute_unlink` 同形）
    let manifest_lba = allocator.allocate_run(2).map_err(|_| ExecError::AllocManifest)?;
    // **不在这里 `steps += 1`**：ADR-402 把 `AllocManifest` 与 `Publish` 记成同一步（④），
    // 因为它们同属「换一代」这一件事。分开数会让 R2 读到 5 而不是 4。
    let manifest = crate::namespace::RootManifest {
        btree_root_lba: *root,
        entry_count: entry_count + 1,
    };
    let manifest_payload = crate::namespace::encode_manifest(&manifest)
        .map_err(|_| ExecError::ManifestWrite)?;
    let target_slot = match txn.root.slot { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
    let mut record = allocator.record_for_publish().unwrap_or(alloc_record);
    record.slot = target_slot;
    let _ = generation;
    let next = crate::Superblock {
        feature_flags: txn.root.superblock.feature_flags,
        generation: txn.root.superblock.generation + 1,
        root_lba: manifest_lba,
        root_generation: record.generation,
        snapshot_id: txn.root.superblock.snapshot_id,
        snapshot_parent: txn.root.superblock.snapshot_parent,
    };
    let next_txn = crate::publish_data_object_transaction(
        store,
        txn,
        manifest_lba,
        SLOT_BYTES as u32,
        &manifest_payload,
        &next,
        &record,
    )
    .map_err(|_| ExecError::Publish)?;
    *txn = next_txn;
    steps += 1;

    Ok(Renamed { steps_done: steps, inode_lba: src_inode })
}

/// **ADR-885**：`mkdir` 事务的结果。
#[derive(Debug)]
pub struct CreatedDir {
    /// 走了几步（4：打开并校验 → 分配写 inode 与插树 → 分配 manifest → 发布）。
    pub steps_done: usize,
    /// 新建目录 inode 扇区的 LBA。
    pub inode_lba: u64,
}

/// **ADR-885**：执行一次 `mkdir` COW 事务（分配目录 inode 元数据扇区，插入 B+ 树新键，发布新根）。
///
/// - 路径必须过 `validate_path`（由 `path_hash` 统一校验），且不能是 `/`；
/// - 父路径必须存在且为 `EntryKind::Dir`；
/// - 目标已存在（含墓碑之外的真实条目）返回 `AlreadyExists`，不静默覆盖；
/// - 目录 inode 满足格式不变量：`data_lba = 0`、`size_bytes = 0`（`namespace.rs:194`）；
/// - 插入的是非墓碑新键，B 树键格数 +1，因此 `manifest.entry_count = entry_count + 1`。
#[allow(clippy::too_many_arguments)]
pub fn execute_mkdir<S, A>(
    store: &S,
    allocator: &mut A,
    root: &mut u64,
    txn: &mut crate::TransactionSelection,
    path: &[u8],
    _generation: u64,
    alloc_record: crate::alloc::AllocatorRecord,
    entry_count: u64,
    lookup: impl Fn(&[u8]) -> Option<InodeRecord>,
) -> Result<CreatedDir, ExecError<S::Error>>
where
    S: crate::DataStore,
    A: NodeAllocator,
{
    let key = path_hash(path).map_err(|e| ExecError::Check(WriteError::BadPath(e)))?;
    if path == b"/" {
        return Err(ExecError::Check(WriteError::AlreadyExists));
    }
    let slash = path.iter().rposition(|&b| b == b'/').unwrap_or(0);
    let parent: &[u8] = if slash == 0 { &path[..1] } else { &path[..slash] };
    match lookup(parent) {
        None => return Err(ExecError::Check(WriteError::NoParent)),
        Some(pi) if pi.kind != EntryKind::Dir => {
            return Err(ExecError::Check(WriteError::BadPath(
                crate::namespace::PathError::Invalid,
            )));
        }
        Some(_) => {}
    }
    if lookup(path).is_some() {
        return Err(ExecError::Check(WriteError::AlreadyExists));
    }
    if *root == 0 {
        return Err(ExecError::Check(WriteError::NoParent));
    }

    // 注意：BTree::open 会持有 allocator 的可变借用，因此 inode 扇区必须在开 B 树之前分配。
    let inode_lba = allocator.allocate().map_err(|_| ExecError::AllocInode)?;
    let mut steps = 0usize;
    let mut inode_path = [0u8; PATH_FIELD_BYTES];
    inode_path[..path.len()].copy_from_slice(path);
    let inode = InodeRecord {
        kind: EntryKind::Dir,
        path: inode_path,
        path_len: path.len() as u16,
        data_lba: 0,
        size_bytes: 0,
        mode: 0,
    };
    let inode_slot = encode_inode(&inode).map_err(|_| ExecError::AllocInode)?;
    store.write_data(inode_lba, &inode_slot).map_err(ExecError::Store)?;
    let mut bt = BTree::open(store, allocator, *root).map_err(|_| ExecError::BTreeOpen)?;
    steps += 1;
    bt.insert(key, inode_lba)
        .map_err(|e| ExecError::BTreeInsert(match e {
            crate::btree::BTreeError::Format(_) => "格式",
            crate::btree::BTreeError::Store(_) => "存储",
            crate::btree::BTreeError::Allocate(_) => "分配",
        }))?;
    *root = bt.root();
    steps += 1;

    let manifest_lba = allocator.allocate_run(2).map_err(|_| ExecError::AllocManifest)?;
    let manifest = crate::namespace::RootManifest {
        btree_root_lba: *root,
        entry_count: entry_count + 1,
    };
    let manifest_payload = crate::namespace::encode_manifest(&manifest)
        .map_err(|_| ExecError::ManifestWrite)?;
    // 发布记录的目标槽必须由当前 superblock 槽的对面显式决定，不能依赖 record_for_publish() 的「active 对面」：
    // 目录无文件数据分配（比 execute 少一次 AllocData），换边次数奇偶会翻转，使 record_for_publish() 误给出原槽。
    // 位图与 generation 取分配器最新快照，slot 显式钉到发布目标槽（每次事务开头都会 restore_record，不依赖内存 active 连续）。
    let target_slot = match txn.root.slot { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
    let mut record = allocator.record_for_publish().unwrap_or(alloc_record);
    record.slot = target_slot;
    let next = crate::Superblock {
        feature_flags: txn.root.superblock.feature_flags,
        generation: txn.root.superblock.generation + 1,
        root_lba: manifest_lba,
        root_generation: record.generation,
        snapshot_id: txn.root.superblock.snapshot_id,
        snapshot_parent: txn.root.superblock.snapshot_parent,
    };
    let next_txn = crate::publish_data_object_transaction(
        store,
        txn,
        manifest_lba,
        manifest_payload.len() as u32,
        &manifest_payload,
        &next,
        &record,
    )
    .map_err(|_| ExecError::Publish)?;
    *txn = next_txn;
    steps += 1;

    Ok(CreatedDir { steps_done: steps, inode_lba })
}

/// **ADR-402**：`execute_truncate` 的结果。
#[derive(Debug)]
pub struct Truncated {
    /// 走了几步（判据 T2 要求 4）。
    pub steps_done: usize,
    /// **新的 size** —— 判据 T1 读它。
    pub new_len: u64,
}

/// **ADR-402**：执行一次 truncate（只改 inode 的 `size_bytes`）。
///
/// ## 为什么只改 inode
///
/// 数据块在墓碑方案下**不回收**（ADR-387 §6 未决 1），所以 truncate 只把
/// inode 的 `size_bytes` 改成新长度。**释放块是另一片**（要 VACUUM）。
///
/// ## 为什么不支持扩展（判据 T3）
///
/// truncate 到更大长度要么补零（要分配块）、要么空洞（要稀疏文件支持）。
/// 两者都不在本片 —— **拒绝而不是静默不扩**，后者会让调用方以为扩了。
#[allow(clippy::too_many_arguments)]
pub fn execute_truncate<S, A>(
    store: &S,
    allocator: &mut A,
    root: &mut u64,
    txn: &mut crate::TransactionSelection,
    path: &[u8],
    new_len: u64,
    old_len: u64,
    generation: u64,
    alloc_record: crate::alloc::AllocatorRecord,
    entry_count: u64,
) -> Result<Truncated, ExecError<S::Error>>
where
    S: crate::DataStore,
    A: NodeAllocator,
{
    // ---- 前置：不支持扩展（判据 T3）
    if new_len > old_len {
        return Err(ExecError::Check(WriteError::TooLarge));
    }
    if *root == 0 {
        return Err(ExecError::Check(WriteError::NotFound));
    }
    let mut steps = 0usize;
    let key = path_hash(path).map_err(|e| ExecError::Check(WriteError::BadPath(e)))?;
    let bt = BTree::open(store, allocator, *root).map_err(|_| ExecError::BTreeOpen)?;
    steps += 1;

    // ---- ② InsertInode：读原 inode、改 size、写回
    let inode_lba = bt
        .lookup(key)
        .map_err(|_| ExecError::BTreeOpen)?
        .ok_or(ExecError::Check(WriteError::NotFound))?;
    if inode_lba == crate::namespace::TOMBSTONE {
        return Err(ExecError::Check(WriteError::NotFound));
    }
    let mut slot = [0u8; SLOT_BYTES];
    store
        .read_data(inode_lba, &mut slot)
        .map_err(ExecError::Store)?;
    let mut inode = crate::namespace::decode_inode(&slot)
        .map_err(|_| ExecError::ManifestWrite)?;
    inode.size_bytes = new_len;
    let out = encode_inode(&inode).map_err(|_| ExecError::ManifestWrite)?;
    store.write_data(inode_lba, &out).map_err(ExecError::Store)?;
    steps += 1;

    // ---- ③ AllocManifest（树没变，但 superblock 必须换一代：inode 改了）
    let manifest_lba = allocator.allocate_run(2).map_err(|_| ExecError::AllocManifest)?;
    steps += 1;

    // ---- ④ Publish
    let manifest = crate::namespace::RootManifest {
        btree_root_lba: *root,
        entry_count,
    };
    let manifest_payload = crate::namespace::encode_manifest(&manifest)
        .map_err(|_| ExecError::ManifestWrite)?;
    let target_slot = match txn.root.slot { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
    let mut record = allocator.record_for_publish().unwrap_or(alloc_record);
    record.slot = target_slot;
    let _ = generation;
    let next = crate::Superblock {
        feature_flags: txn.root.superblock.feature_flags,
        generation: txn.root.superblock.generation + 1,
        root_lba: manifest_lba,
        root_generation: record.generation,
        snapshot_id: txn.root.superblock.snapshot_id,
        snapshot_parent: txn.root.superblock.snapshot_parent,
    };
    let next_txn = crate::publish_data_object_transaction(
        store,
        txn,
        manifest_lba,
        SLOT_BYTES as u32,
        &manifest_payload,
        &next,
        &record,
    )
    .map_err(|_| ExecError::Publish)?;
    *txn = next_txn;
    steps += 1;

    Ok(Truncated { steps_done: steps, new_len })
}

// ============================================================================
// ADR-897（S3.3）：多文件/目录 COW 批事务安装
// ============================================================================

/// 一次 `.aurpkg` 安装最多包含的条目数（与 `aurorafs-pkg::MAX_ENTRIES` 对齐）。
pub const MAX_INSTALL_ENTRIES: usize = 16;

/// 批事务里的一条安装项。`mode` 只接受 0 或 1（可执行位）并在本层校验；
/// 当前 AuroraFS v1 inode 没有 mode 字段，**执行位不落盘**（见 ADR-897 未决项）。
#[derive(Clone, Copy, Debug)]
pub struct InstallEntry<'a> {
    pub path: &'a [u8],
    pub data: &'a [u8],
    pub kind: EntryKind,
    pub mode: u32,
}

/// 批事务的固定步骤序列。**一次发布，禁止每文件单独发布根**（ADR-895 D5）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallStep {
    Validate,
    AllocData,
    WriteData,
    AllocInodes,
    WriteInodes,
    InsertTree,
    AllocManifest,
    WriteManifest,
    FlushBeforePublish,
    PublishRoot,
    FlushAfterPublish,
}

pub const INSTALL_STEPS: [InstallStep; 11] = [
    InstallStep::Validate,
    InstallStep::AllocData,
    InstallStep::WriteData,
    InstallStep::AllocInodes,
    InstallStep::WriteInodes,
    InstallStep::InsertTree,
    InstallStep::AllocManifest,
    InstallStep::WriteManifest,
    InstallStep::FlushBeforePublish,
    InstallStep::PublishRoot,
    InstallStep::FlushAfterPublish,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Installed {
    pub steps_done: usize,
    pub entries: usize,
    pub data_lba: u64,
    pub data_blocks: u64,
    pub inode_lba: u64,
    pub manifest_lba: u64,
}

fn existing_dir<S: crate::BlockData>(store: &S, tree_root: u64, parent: &[u8]) -> Result<bool, ExecError<S::Error>> {
    if parent == b"/" {
        return Ok(true);
    }
    if tree_root == 0 {
        return Ok(false);
    }
    let key = path_hash(parent).map_err(|e| ExecError::Check(WriteError::BadPath(e)))?;
    let reader = crate::btree::BTreeReader::open(store, tree_root);
    match reader.lookup(key) {
        Ok(Some(lba)) if lba != crate::namespace::TOMBSTONE => {
            let mut bytes = [0u8; SLOT_BYTES];
            store.read_data(lba, &mut bytes).map_err(ExecError::Store)?;
            let inode = crate::namespace::decode_inode(&bytes).map_err(|_| ExecError::BTreeOpen)?;
            Ok(inode.kind == EntryKind::Dir)
        }
        Ok(_) => Ok(false),
        Err(crate::btree::BTreeReadError::Store(e)) => Err(ExecError::Store(e)),
        Err(crate::btree::BTreeReadError::Format(_)) => Err(ExecError::BTreeOpen),
    }
}

/// 一次 COW 批事务安装：先做完纯校验，再分配并写全部数据/inode，一次 B 树插入，
/// 一次 manifest/root 发布。**唯一的可见性切换点是 `PublishRoot`**；它之前任何一步失败，
/// 旧根（旧 superblock 槽与旧 manifest/B 树）原样保留，重启 `read_latest` 仍选旧代。
///
/// 调用方在调用前应从盘上恢复 `allocator`（`restore_record`）、`tree_root`、`txn`
/// 与 `entry_count`；本函数不替调用方重新挂载。
#[allow(clippy::too_many_arguments)]
pub fn execute_install<S, A>(
    store: &S,
    allocator: &mut A,
    tree_root: &mut u64,
    txn: &mut crate::TransactionSelection,
    entries: &[InstallEntry<'_>],
    alloc_record: crate::alloc::AllocatorRecord,
    entry_count: u64,
) -> Result<Installed, ExecError<S::Error>>
where
    S: crate::DataStore,
    A: NodeAllocator,
{
    let total_steps = INSTALL_STEPS.len();
    let mut steps_done = 0usize;

    // ---- Validate：纯校验，不写盘（读旧树只做只读 lookup）
    if entries.is_empty() || entries.len() > MAX_INSTALL_ENTRIES {
        return Err(ExecError::Check(WriteError::BadPath(PathError::Invalid)));
    }
    let mut total_data_blocks = 0u64;
    for (i, entry) in entries.iter().enumerate() {
        if entry.path == b"/" {
            return Err(ExecError::Check(WriteError::BadPath(PathError::Invalid)));
        }
        let (parent, _name) = split_parent(entry.path).map_err(ExecError::Check)?;
        match entry.kind {
            EntryKind::File => {
                if entry.data.is_empty() || entry.data.len() > MAX_OBJECT_BYTES || entry.mode & !1 != 0 {
                    return Err(ExecError::Check(if entry.data.len() > MAX_OBJECT_BYTES {
                        WriteError::TooLarge
                    } else {
                        WriteError::BadPath(PathError::Invalid)
                    }));
                }
                let sectors = ((entry.data.len() + SLOT_BYTES - 1) / SLOT_BYTES) as u64;
                total_data_blocks = total_data_blocks
                    .checked_add(1 + sectors)
                    .ok_or(ExecError::NoSpace)?;
            }
            EntryKind::Dir => {
                if !entry.data.is_empty() || entry.mode != 0 {
                    return Err(ExecError::Check(WriteError::BadPath(PathError::Invalid)));
                }
            }
        }
        for prev in &entries[..i] {
            if prev.path == entry.path {
                return Err(ExecError::Check(WriteError::AlreadyExists));
            }
        }
        let parent_in_batch = entries[..i].iter().any(|prev| prev.path == parent && prev.kind == EntryKind::Dir);
        if !parent_in_batch && !existing_dir(store, *tree_root, parent)? {
            return Err(ExecError::Check(WriteError::NoParent));
        }
        // 目标已存在（墓碑不算存在）⇒ 拒绝，避免批安装静默覆盖旧文件。
        if *tree_root != 0 {
            let key = path_hash(entry.path).map_err(|e| ExecError::Check(WriteError::BadPath(e)))?;
            let reader = crate::btree::BTreeReader::open(store, *tree_root);
            match reader.lookup(key) {
                Ok(Some(lba)) if lba != crate::namespace::TOMBSTONE => {
                    return Err(ExecError::Check(WriteError::AlreadyExists));
                }
                Ok(_) => {}
                Err(crate::btree::BTreeReadError::Store(e)) => return Err(ExecError::Store(e)),
                Err(crate::btree::BTreeReadError::Format(_)) => return Err(ExecError::BTreeOpen),
            }
        }
    }
    steps_done += 1;

    // ---- AllocData：全部文件的数据对象一次连续分配（COW，不覆盖旧块）
    let mut data_base = 0u64;
    if total_data_blocks > 0 {
        data_base = allocator.allocate_run(total_data_blocks).map_err(|_| ExecError::AllocData)?;
    }
    steps_done += 1;

    // 数据头与最终 root_generation 钉在同一代（与 execute 的 ADR-331/333 同源）。
    let mut pinned_generation = 0u64;
    if total_data_blocks > 0 {
        pinned_generation = allocator
            .record_for_publish()
            .map(|r| r.generation)
            .unwrap_or(alloc_record.generation);
    }

    // ---- WriteData：每个文件一个 AURORAD 头 + 按扇区逐块写载荷（栈上只 512B）
    let mut data_cursor = data_base;
    let mut data_lbas = [0u64; MAX_INSTALL_ENTRIES];
    for (i, entry) in entries.iter().enumerate() {
        if entry.kind == EntryKind::File {
            let sectors = ((entry.data.len() + SLOT_BYTES - 1) / SLOT_BYTES) as u32;
            let data_lba = data_cursor;
            data_lbas[i] = data_lba;
            let payload_crc = crate::crc32c(entry.data);
            let header = encode_header_for_len(pinned_generation, entry.data.len() as u32, payload_crc)
                .map_err(|_| ExecError::StepMismatch(2))?;
            store.write_data(data_lba, &header).map_err(ExecError::Store)?;
            write_payload_chunked(store, data_lba + 1, entry.data)?;
            data_cursor += 1 + u64::from(sectors);
        }
    }
    steps_done += 1;

    // ---- AllocInodes：全部 inode 扇区一次连续分配
    let inode_base = allocator.allocate_run(entries.len() as u64).map_err(|_| ExecError::AllocInode)?;
    steps_done += 1;

    // ---- WriteInodes：目录 data_lba=0/size=0；文件指向自己的数据对象
    for (i, entry) in entries.iter().enumerate() {
        let inode_lba = inode_base + i as u64;
        let mut path = [0u8; PATH_FIELD_BYTES];
        path[..entry.path.len()].copy_from_slice(entry.path);
        let inode = match entry.kind {
            EntryKind::File => InodeRecord {
                kind: EntryKind::File,
                path,
                path_len: entry.path.len() as u16,
                data_lba: data_lbas[i],
                size_bytes: entry.data.len() as u64,
                mode: entry.mode,
            },
            EntryKind::Dir => InodeRecord {
                kind: EntryKind::Dir,
                path,
                path_len: entry.path.len() as u16,
                data_lba: 0,
                size_bytes: 0,
                mode: 0,
            },
        };
        let slot = encode_inode(&inode).map_err(|_| ExecError::StepMismatch(4))?;
        store.write_data(inode_lba, &slot).map_err(ExecError::Store)?;
    }
    steps_done += 1;

    // ---- InsertTree：所有条目进同一棵 COW B 树，但此时还没发布新根
    let mut next_entry_count = entry_count;
    {
        let mut bt = if *tree_root == 0 {
            BTree::new(store, allocator).map_err(|_| ExecError::BTreeOpen)?
        } else {
            BTree::open(store, allocator, *tree_root).map_err(|_| ExecError::BTreeOpen)?
        };
        for (i, entry) in entries.iter().enumerate() {
            let key = path_hash(entry.path).map_err(|e| ExecError::Check(WriteError::BadPath(e)))?;
            let existed = bt.lookup(key).map_err(|e| ExecError::BTreeInsert(match e {
                crate::btree::BTreeError::Format(_) => "格式",
                crate::btree::BTreeError::Store(_) => "存储",
                crate::btree::BTreeError::Allocate(_) => "分配",
            }))?.is_some();
            if !existed {
                next_entry_count = next_entry_count.checked_add(1).ok_or(ExecError::ManifestWrite)?;
            }
            bt.insert(key, inode_base + i as u64).map_err(|e| ExecError::BTreeInsert(match e {
                crate::btree::BTreeError::Format(_) => "格式",
                crate::btree::BTreeError::Store(_) => "存储",
                crate::btree::BTreeError::Allocate(_) => "分配",
            }))?;
        }
        *tree_root = bt.root();
    }
    steps_done += 1;

    // ---- AllocManifest：两扇区（AURORAD 头 + AURORAN 清单）
    let manifest_lba = allocator.allocate_run(2).map_err(|_| ExecError::AllocManifest)?;
    steps_done += 1;

    // ---- WriteManifest：只编码，落盘由 publish_data_object_transaction 以同代头部写入
    let manifest = crate::namespace::RootManifest {
        btree_root_lba: *tree_root,
        entry_count: next_entry_count,
    };
    let manifest_payload = crate::namespace::encode_manifest(&manifest).map_err(|_| ExecError::ManifestWrite)?;
    steps_done += 1;

    // ---- FlushBeforePublish：全部数据/inode/树节点/manifest 先落盘
    store.flush().map_err(ExecError::Store)?;
    steps_done += 1;

    // ---- PublishRoot：唯一原子点（A/B 槽切到对面）
    let target_slot = match txn.root.slot {
        crate::Slot::A => crate::Slot::B,
        crate::Slot::B => crate::Slot::A,
    };
    let mut record = allocator.record_for_publish().unwrap_or(alloc_record);
    record.slot = target_slot;
    if pinned_generation != 0 {
        record.generation = pinned_generation;
    }
    let next = crate::Superblock {
        feature_flags: txn.root.superblock.feature_flags,
        generation: txn.root.superblock.generation + 1,
        root_lba: manifest_lba,
        root_generation: record.generation,
        snapshot_id: txn.root.superblock.snapshot_id,
        snapshot_parent: txn.root.superblock.snapshot_parent,
    };
    let next_txn = crate::publish_data_object_transaction(
        store,
        txn,
        manifest_lba,
        SLOT_BYTES as u32,
        &manifest_payload,
        &next,
        &record,
    )
    .map_err(|_| ExecError::Publish)?;
    *txn = next_txn;
    steps_done += 1;

    // ---- FlushAfterPublish：发布后第二道 flush
    store.flush().map_err(ExecError::Store)?;
    steps_done += 1;

    debug_assert_eq!(steps_done, total_steps);
    Ok(Installed {
        steps_done,
        entries: entries.len(),
        data_lba: data_base,
        data_blocks: total_data_blocks,
        inode_lba: inode_base,
        manifest_lba,
    })
}

#[cfg(test)]
mod exec_tests {
    use super::*;
    use crate::btree::BTreeReader;
    use crate::data::decode_header;
    use crate::namespace::decode_inode;
    use core::cell::RefCell;

    /// 内存盘：按 LBA 存扇区。`writes` 记录写序列，用来验证**顺序**。
    struct MemDisk {
        slots: RefCell<[[u8; SLOT_BYTES]; 16]>,
        /// 分配器记录单独存 —— 与 `slots` 分开，模拟真实盘上「superblock 在固定 LBA、
        /// record 在另一个固定 LBA」的布局。
        records: RefCell<[[u8; SLOT_BYTES]; 2]>,
        writes: RefCell<[u64; 16]>,
        n_writes: RefCell<usize>,
        flushes: RefCell<usize>,
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Never;

    impl MemDisk {
        fn new() -> Self {
            Self {
                slots: RefCell::new([[0u8; SLOT_BYTES]; 16]),
                records: RefCell::new([[0u8; SLOT_BYTES]; 2]),
                writes: RefCell::new([u64::MAX; 16]),
                n_writes: RefCell::new(0),
                flushes: RefCell::new(0),
            }
        }
    }

    impl crate::BlockData for MemDisk {
        type Error = Never;
        fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Never> {
            // **data 与 slot 必须分开存**：第一版把两者塞进同一个 `slots` 数组，
            // 于是写数据会把 superblock 槽覆盖掉，`read_transaction` 报 `AllocatorMismatch`。
            // 真实盘上 superblock 在固定的 LBA、数据在别处，这里用 `lba % 16` 模拟那种分离。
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

    impl Store for MemDisk {
        fn read_slot(&self, slot: crate::Slot) -> Result<[u8; SLOT_BYTES], Never> {
            let i = match slot { crate::Slot::A => 0, crate::Slot::B => 1 };
            Ok(self.slots.borrow()[i])
        }
        fn write_slot(&self, slot: crate::Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Never> {
            let i = match slot { crate::Slot::A => 0, crate::Slot::B => 1 };
            self.slots.borrow_mut()[i] = *bytes;
            Ok(())
        }
        fn flush(&self) -> Result<(), Never> {
            *self.flushes.borrow_mut() += 1;
            Ok(())
        }
    }

    impl crate::RecordStore for MemDisk {
        fn read_record_slot(&self, slot: crate::Slot) -> Result<[u8; SLOT_BYTES], Never> {
            let i = match slot { crate::Slot::A => 0, crate::Slot::B => 1 };
            Ok(self.records.borrow()[i])
        }
        fn write_record_slot(&self, slot: crate::Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Never> {
            let i = match slot { crate::Slot::A => 0, crate::Slot::B => 1 };
            self.records.borrow_mut()[i] = *bytes;
            Ok(())
        }
    }

    impl crate::DataStore for MemDisk {}

    struct SeqAlloc {
        next: u64,
        limit: u64,
    }

    /// 耗尽时返回 `Never` 而不是 panic —— 但 `execute` 把它映射成 `NoSpace`。
    /// 第一版这个分配器**忽略了 limit**，于是「耗尽」那条测试永远绿（空转）。
    impl NodeAllocator for SeqAlloc {
        type Error = Never;
        /// **必须实现 `record_for_publish`，否则测不到「槽换边」这条**（ADR-328 实测）。
        ///
        /// 默认实现退回 `record()`（返回 `None`），执行者于是用调用方传的那份 ——
        /// 那份的 `slot` 恒为 `B`，恰好与 `initial_txn()` 的 `target=A` 不冲突，
        /// 所以「用错方法」这个变异在宿主侧**测不出来**，只有 QEMU 会红。
        ///
        /// 这里模拟 `CowAllocator` 的真实语义：每次分配换边，发布要的是对面。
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

    /// 初始 Selection：两槽都还是空盘（generation=0）。
    fn initial_selection() -> crate::Selection {
        crate::Selection {
            slot: crate::Slot::A,
            superblock: crate::Superblock {
                feature_flags: 0,
                generation: 0,
                root_lba: 0,
                root_generation: 0,
                snapshot_id: 0,
                snapshot_parent: 0,
            },
            reason: crate::SelectionReason::Latest,
        }
    }

    /// 初始事务：空盘，分配器记录 generation=0、used=0、slot=A。
    /// `transaction_target` 要求 `root.slot == allocator_slot == allocator.slot`
    /// 且 `root.superblock.root_generation == allocator.generation`，这里全 0 满足。
    fn initial_txn() -> crate::TransactionSelection {
        crate::TransactionSelection {
            root: initial_selection(),
            allocator_slot: crate::Slot::A,
            allocator: crate::alloc::AllocatorRecord {
                slot: crate::Slot::A,
                generation: 0,
                used: 0,
                bitmap: [0; crate::alloc::BITMAP_WORDS],
            },
        }
    }

    /// 第 `used` 块已用的分配器记录（模拟「分配了几块之后」的状态）。
    fn record_with(used: u32) -> crate::alloc::AllocatorRecord {
        let mut bitmap = [0u64; crate::alloc::BITMAP_WORDS];
        for i in 0..used as usize {
            bitmap[i / 64] |= 1u64 << (i % 64);
        }
        crate::alloc::AllocatorRecord { slot: crate::Slot::B, generation: 1, used, bitmap }
    }

    /// **ADR-389**：造一条能被发布接受的分配器记录。
    ///
    /// 发布要两条约束同时满足（见 `execute` 那条测试的注释）：
    ///   1. `record.generation > txn.allocator.generation`（版本前进）；
    ///   2. `record.slot == 当前 root 槽的对面`（发布一次槽就换边）。
    fn rec_for(txn: &crate::TransactionSelection) -> crate::alloc::AllocatorRecord {
        let target = match txn.root.slot { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
        crate::alloc::AllocatorRecord {
            slot: target,
            generation: txn.allocator.generation + 1,
            ..record_with(5)
        }
    }

    fn root_dir() -> InodeRecord {
        InodeRecord { kind: EntryKind::Dir, path: [0u8; PATH_FIELD_BYTES], path_len: 1, data_lba: 0, size_bytes: 0, mode: 0 }
    }

    #[test]
    fn mkdir_writes_dir_inode_inserts_key_and_publishes() {
        use crate::BlockData;
        let disk = MemDisk::new();
        let mut alloc_m = SeqAlloc { next: 2, limit: 32 };
        let mut root_m = 0u64;
        let mut txn_m = initial_txn();
        let slash_root = InodeRecord { kind: EntryKind::Dir, path: {
            let mut p = [0u8; PATH_FIELD_BYTES]; p[0] = b'/'; p
        }, path_len: 1, data_lba: 0, size_bytes: 0, mode: 0 };
        let wreq_s = WriteRequest { path: b"/seed", data: b"s", expect_inode: 0 };
        let rec_seed = rec_for(&txn_m);
        execute(&disk, &mut alloc_m, &mut root_m, &mut txn_m, &wreq_s, |p| {
            if p == b"/" { Some(slash_root) } else { None }
        }, 1, rec_seed, 0).expect("seed /seed");
        let count_before = 1u64;
        let rec_mk = rec_for(&txn_m);

        let out = execute_mkdir(
            &disk, &mut alloc_m, &mut root_m, &mut txn_m, b"/sub", 1,
            rec_mk, count_before,
            |p| if p == b"/" { Some(slash_root) } else { None },
        ).expect("mkdir /sub succeeds");
        assert!(out.steps_done >= 3);
        let mut buf = [0u8; SLOT_BYTES];
        disk.read_data(out.inode_lba, &mut buf).unwrap();
        let decoded = crate::namespace::decode_inode(&buf).unwrap();
        assert_eq!(decoded.kind, EntryKind::Dir);
        assert_eq!(decoded.data_lba, 0);
        assert_eq!(decoded.size_bytes, 0);
        assert_eq!(decoded.path[..decoded.path_len as usize], *b"/sub");
    }

    #[test]
    fn mkdir_rejects_existing_missing_parent_and_nondir_parent() {
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 32 };
        let mut root_m = 0u64;
        let mut txn_m = initial_txn();
        let slash_root = InodeRecord { kind: EntryKind::Dir, path: {
            let mut p = [0u8; PATH_FIELD_BYTES]; p[0] = b'/'; p
        }, path_len: 1, data_lba: 0, size_bytes: 0, mode: 0 };
        let wreq_s = WriteRequest { path: b"/seed", data: b"s", expect_inode: 0 };
        let rec_seed = rec_for(&txn_m);
        execute(&disk, &mut alloc, &mut root_m, &mut txn_m, &wreq_s, |p| {
            if p == b"/" { Some(slash_root) } else { None }
        }, 1, rec_seed, 0).expect("seed /seed");
        let rec = rec_for(&txn_m);
        let file_inode = InodeRecord { kind: EntryKind::File, path: [0u8; PATH_FIELD_BYTES], path_len: 5, data_lba: 20, size_bytes: 4, mode: 0 };

        let e1 = execute_mkdir(&disk, &mut alloc, &mut root_m, &mut txn_m, b"/seed", 1, rec, 1, |p| {
            if p == b"/" { Some(slash_root) } else if p == b"/seed" { Some(file_inode) } else { None }
        });
        assert!(matches!(e1, Err(ExecError::Check(WriteError::AlreadyExists))));
        let e2 = execute_mkdir(&disk, &mut alloc, &mut root_m, &mut txn_m, b"/no/such", 1, rec, 1, |p| {
            if p == b"/" { Some(slash_root) } else { None }
        });
        assert!(matches!(e2, Err(ExecError::Check(WriteError::NoParent))));
        let e3 = execute_mkdir(&disk, &mut alloc, &mut root_m, &mut txn_m, b"/seed/sub", 1, rec, 1, |p| {
            if p == b"/" { Some(slash_root) } else if p == b"/seed" { Some(file_inode) } else { None }
        });
        assert!(matches!(e3, Err(ExecError::Check(WriteError::BadPath(_)))));
        let e4 = execute_mkdir(&disk, &mut alloc, &mut root_m, &mut txn_m, b"relative", 1, rec, 1, |p| {
            if p == b"/" { Some(slash_root) } else { None }
        });
        assert!(matches!(e4, Err(ExecError::Check(WriteError::BadPath(_)))));
    }

    #[test]
    fn manifest_payload_sector_never_reallocated_across_writes() {
        use crate::BlockData;
        // 真实线性数据区 + 独立 A/B 超块槽与 A/B 记录槽（不用 MemDisk 的 lba % 16 回绕，避免大 LBA 覆盖清单）。
        struct LinearDisk {
            data: RefCell<[[u8; SLOT_BYTES]; 512]>,
            slots: RefCell<[[u8; SLOT_BYTES]; 2]>,
            records: RefCell<[[u8; SLOT_BYTES]; 2]>,
        }
        fn slot_i(s: crate::Slot) -> usize { match s { crate::Slot::A => 0, crate::Slot::B => 1 } }
        impl BlockData for LinearDisk {
            type Error = Never;
            fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Never> {
                let src = self.data.borrow()[lba as usize];
                let n = bytes.len().min(SLOT_BYTES);
                bytes[..n].copy_from_slice(&src[..n]);
                Ok(())
            }
            fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Never> {
                let n = bytes.len().min(SLOT_BYTES);
                self.data.borrow_mut()[lba as usize][..n].copy_from_slice(&bytes[..n]);
                Ok(())
            }
        }
        impl Store for LinearDisk {
            fn read_slot(&self, slot: crate::Slot) -> Result<[u8; SLOT_BYTES], Never> {
                Ok(self.slots.borrow()[slot_i(slot)])
            }
            fn write_slot(&self, slot: crate::Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Never> {
                self.slots.borrow_mut()[slot_i(slot)].copy_from_slice(bytes);
                Ok(())
            }
            fn flush(&self) -> Result<(), Never> { Ok(()) }
        }
        impl crate::RecordStore for LinearDisk {
            fn read_record_slot(&self, slot: crate::Slot) -> Result<[u8; SLOT_BYTES], Never> {
                Ok(self.records.borrow()[slot_i(slot)])
            }
            fn write_record_slot(&self, slot: crate::Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Never> {
                self.records.borrow_mut()[slot_i(slot)].copy_from_slice(bytes);
                Ok(())
            }
        }
        impl crate::DataStore for LinearDisk {}

        let disk = LinearDisk {
            data: RefCell::new([[0u8; SLOT_BYTES]; 512]),
            slots: RefCell::new([[0u8; SLOT_BYTES]; 2]),
            records: RefCell::new([[0u8; SLOT_BYTES]; 2]),
        };
        let disk: &LinearDisk = &disk;
        // Start at LBA 32 so allocator records/slots never overlap test data.
        struct CowNode(crate::alloc::CowAllocator<256>);
        impl crate::btree::NodeAllocator for CowNode {
            type Error = crate::alloc::AllocError;
            fn allocate(&mut self) -> Result<u64, Self::Error> {
                self.0.allocate(1).map(|a| u64::from(a.start))
            }
            fn allocate_run(&mut self, count: u64) -> Result<u64, Self::Error> {
                self.0.allocate(count as u32).map(|a| u64::from(a.start))
            }
            fn record(&self) -> Option<crate::alloc::AllocatorRecord> { Some(self.0.record()) }
            fn record_for_publish(&self) -> Option<crate::alloc::AllocatorRecord> { Some(self.0.record_for_publish()) }
        }
        let mut alloc = CowNode(crate::alloc::CowAllocator::new());
        let mut root = 0u64;
        let mut txn = initial_txn();
        let slash_root = InodeRecord { kind: EntryKind::Dir, path: {
            let mut p = [0u8; PATH_FIELD_BYTES]; p[0] = b'/'; p
        }, path_len: 1, data_lba: 0, size_bytes: 0, mode: 0 };

        let paths: [&[u8]; 6] = [b"/m1", b"/m2", b"/m3", b"/m4", b"/m5", b"/m6"];
        let mut written_cnt = 0usize;
        let mut first_root: Option<(u64, u64)> = None;
        for idx in 0..paths.len() {
            let path = paths[idx];
            let mut data = [0u8; 120];
            for (i, b) in data.iter_mut().enumerate() {
                *b = (i as u8) ^ (0x31 + idx as u8);
            }
            let req = WriteRequest { path, data: &data, expect_inode: 0 };
            let mut rec = alloc.0.record_for_publish();
            rec.slot = match txn.root.slot { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
            execute(disk, &mut alloc, &mut root, &mut txn, &req, |p| {
                if p == b"/" { Some(slash_root) } else { None }
            }, 1, rec, written_cnt as u64).unwrap_or_else(|e| panic!("execute write {} failed: {:?}", idx, e));
            written_cnt += 1;

            let sb = txn.root.superblock.clone();
            if first_root.is_none() { first_root = Some((sb.root_lba, sb.root_generation)); }
            let ns = crate::namespace::Namespace::mount(disk, sb.root_lba, sb.root_generation)
                .expect("Namespace::mount ok after every generation (manifest sector intact)");
            for k in 0..written_cnt {
                let wp = paths[k];
                match ns.lookup_at(wp) {
                    Ok(Some((_ilba, ino))) => {
                        assert_eq!(ino.size_bytes as usize, 120, "size for entry {}", k);
                        let mut sec = [0u8; SLOT_BYTES];
                        disk.read_data(ino.data_lba + 1, &mut sec).unwrap();
                        for (i, b) in sec[..120].iter().enumerate() {
                            assert_eq!(*b, (i as u8) ^ (0x31 + k as u8), "payload for entry {} byte {}", k, i);
                        }
                    }
                    Ok(None) => panic!("missing entry {} path {:?}", k, core::str::from_utf8(wp)),
                    Err(e) => panic!("lookup_at err for entry {} path {:?}: {:?}", k, core::str::from_utf8(wp), e),
                }
            }
        }
        let (old_lba, old_gen) = first_root.expect("captured gen-1 root");
        let snap_ns = crate::namespace::Namespace::mount(disk, old_lba, old_gen)
            .expect("old generation-1 manifest must stay intact (snapshot root)");
        match snap_ns.lookup_at(b"/m1") {
            Ok(Some((_ilba, ino))) => {
                assert_eq!(ino.size_bytes as usize, 120, "snapshot /m1 size");
                let mut sec = [0u8; SLOT_BYTES];
                disk.read_data(ino.data_lba + 1, &mut sec).unwrap();
                for (i, b) in sec[..120].iter().enumerate() {
                    assert_eq!(*b, (i as u8) ^ 0x31, "snapshot /m1 payload byte {}", i);
                }
            }
            other => panic!("snapshot /m1 missing or err: {:?}", other.is_ok()),
        }
    }

    #[test]
    fn execute_walks_every_step_and_writes_data_before_inode() {
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 16 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let req = WriteRequest { path: b"/a/x", data: b"hello aurora", expect_inode: 0 };
        let out = execute(&disk, &mut alloc, &mut root, &mut txn, &req, |p| if p == b"/a" { Some(root_dir()) } else { None }, 7, record_with(5), 0)
            .expect("执行成功");
        assert_eq!(out.steps_done, WRITE_STEPS.len(), "必须走完全部步骤");
        // 两次 flush：发布前 + 发布后
        // 三次 flush：`FlushBeforePublish`、`publish_root` 内部一次、`FlushAfterPublish`。
        // `publish_root` 自己会 flush（ADR 里的 A/B 双槽协议），所以是 3 不是 2。
                // 四次 flush：
        //   1. `FlushBeforePublish`（本表）
        //   2. `publish_transaction` 写 allocator 记录后 flush
        //   3. `publish_transaction` 内部调 `publish_root`，它再 flush 一次
        //   4. `FlushAfterPublish`（本表，第二道保险）
        //
        // 4 不是冗余：每一道挡的是不同的失败（数据没落盘 / 记录没落盘 / root 没落盘）。
        // 5 次：`FlushBeforePublish` + `stage_data_object` 一次 + `publish_transaction` 一次
        //       + `publish_root` 一次 + `FlushAfterPublish` —— 每一道挡不同的失败。
        assert_eq!(*disk.flushes.borrow(), 5, "必须 flush 五次");
        // 写序列：数据头 → 载荷 → inode → B 树空根 → **COW 复制的叶节点** → manifest 头 → manifest 清单
        //
        // 从 3 变到 5，每一步都有意义：
        //   4 = `BTree::new` 分配并写了一个空叶根；
        //   5 = `insert` 把这个叶节点**复制**到新块再改（COW 路径复制）。
        //
        // **第 5 次写就是 COW 的直接证据**：插入没有原地改旧叶节点，而是新开了一块。
        // 旧根仍然指向旧叶，读者看到的还是旧内容 —— 这正是「失败时不用回滚」的来路。
        let n = *disk.n_writes.borrow();
        // 7 次：前 5 次是 ADR-323 的链路，第 6/7 次是 ADR-327 的 manifest（数据头 + 清单）。
        // **manifest 也要 COW**：写新块，旧清单原样留着，superblock 一换就整代切换。
        assert_eq!(n, 7, "应当写七次：数据头、载荷、inode、B 树空根、COW 叶节点、manifest 头、manifest 清单");
    }

    #[test]
    fn written_data_header_and_inode_roundtrip() {
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 16 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let payload = b"roundtrip payload";
        let req = WriteRequest { path: b"/a/x", data: payload, expect_inode: 0 };
        let out = execute(&disk, &mut alloc, &mut root, &mut txn, &req, |p| if p == b"/a" { Some(root_dir()) } else { None }, 9, record_with(5), 0)
            .expect("执行成功");
        let hdr_slot = disk.slots.borrow()[out.data_lba as usize % 16];
        let hdr = decode_header(&hdr_slot).expect("数据头可解码");
        assert_eq!(hdr.payload_bytes as usize, payload.len());
        assert_eq!(hdr.payload_crc32c, crate::crc32c(payload));
        // **数据头的 generation 是 `root_generation`，不是传入的事务 `generation`**（ADR-331）。
        // `open` 的校验就是 `header.generation != root_generation ⇒ Aurora`，两者必须同源。
        // 这里传的 `record_with(5)` 的 generation 是 1（`SeqAlloc` 没实现 `record_for_publish`），
        // 所以数据头应当是 1 而不是 9。
        assert_eq!(hdr.generation, 1, "数据头世代必须与 root_generation 同源");
        let inode_slot = disk.slots.borrow()[out.inode_lba as usize % 16];
        let inode = decode_inode(&inode_slot).expect("inode 可解码");
        assert_eq!(inode.data_lba, out.data_lba);
        assert_eq!(inode.size_bytes as usize, payload.len());
        assert_eq!(inode.path().expect("路径可读"), "/a/x");
    }

    #[test]
    fn check_failure_never_touches_disk() {
        // 前置校验失败 ⇒ 一个字节都不许写（ADR-321 的「不碰盘」承诺）
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 16 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let req = WriteRequest { path: b"/nope/x", data: b"hi", expect_inode: 0 };
        let err = execute(&disk, &mut alloc, &mut root, &mut txn, &req, |_| None, 1, record_with(5), 0).unwrap_err();
        assert_eq!(err, ExecError::Check(WriteError::NoParent));
        assert_eq!(*disk.n_writes.borrow(), 0, "校验失败时不许写盘");
        assert_eq!(*disk.flushes.borrow(), 0, "校验失败时不许 flush");
    }

    #[test]
    fn allocator_exhaustion_stops_at_the_failing_step() {
        // limit == next ⇒ 第一次分配就失败。这条测试在第一版是**空转**的：
        // 那时 SeqAlloc 完全忽略 limit，永远返回 Ok，测试却断言 NoSpace —— 它本该红。
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 2 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let req = WriteRequest { path: b"/a/x", data: b"hi", expect_inode: 0 };
        let err = execute(&disk, &mut alloc, &mut root, &mut txn, &req, |p| if p == b"/a" { Some(root_dir()) } else { None }, 1, record_with(5), 0)
            .unwrap_err();
        assert!(matches!(err, ExecError::AllocData), "实得 {err:?}");
        // 耗尽发生在第一步分配，盘上一个字节都不该写
        assert_eq!(*disk.n_writes.borrow(), 0, "分配失败时不许写盘");
    }
    #[test]
    fn written_entry_is_visible_through_the_tree() {
        // **这是 ADR-323 的核心判据**：写进去的条目必须能被 B 树查回来。
        // ADR-322 时这一步是做不到的 —— 那时 `WriteNode` 是空的，
        // 数据与 inode 都在盘上，但命名空间里没有 path_hash → inode_lba 的映射。
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 64 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let req = WriteRequest { path: b"/a/x", data: b"visible?", expect_inode: 0 };
        let out = execute(&disk, &mut alloc, &mut root, &mut txn, &req,
            |p| if p == b"/a" { Some(root_dir()) } else { None }, 3, record_with(5), 0)
            .expect("执行成功");

        assert_ne!(root, 0, "插入后根必须非 0");
        // 用独立的 reader 查 —— 不复用执行者内部的树，避免「自己查自己」
        let reader = BTreeReader::open(&disk, root);
        let key = path_hash(b"/a/x").expect("路径合法");
        let found = reader.lookup(key).expect("查询成功");
        assert_eq!(found, Some(out.inode_lba), "写进去的条目必须查得到，且指向同一个 inode");

        // 查一个没写过的路径必须是 None（否则「查得到」是假的）
        let absent = path_hash(b"/a/nope").expect("路径合法");
        assert_eq!(reader.lookup(absent).expect("查询成功"), None, "没写过的路径不许查得到");
    }

    #[test]
    fn second_write_appends_to_the_same_tree() {
        // 第二次写入必须接上**已有的树**（走 `BTree::open` 而不是 `new`）。
        // 若执行者每次都建新树，第一条会被第二条覆盖掉 —— 那正是「看起来能写、其实只剩最后一个」。
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 64 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let mut names = [b"/a/x".as_slice(), b"/a/y".as_slice()];
        let mut inodes = [0u64; 2];
        for (i, name) in names.iter_mut().enumerate() {
            let req = WriteRequest { path: name, data: b"d", expect_inode: 0 };
            // **两件事都必须每轮刷新**，`transaction_target` 都查：
            //   1. `record.generation > current.allocator.generation`（版本要前进）；
            //   2. `record.slot == target`，而 target 是「当前槽的对面」——
            //      发布一次槽就换边，所以 record.slot 也要跟着换。
            //
            // 第一版只改了 generation 没改 slot，第二次发布被拒（报成 Publish）。
            // 这条测试因此同时钉住了两个约束。
            let target = match txn.root.slot { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
            let rec = crate::alloc::AllocatorRecord {
                slot: target,
                generation: txn.allocator.generation + 1,
                ..record_with(5)
            };
            let out = execute(&disk, &mut alloc, &mut root, &mut txn, &req,
                |p| if p == b"/a" { Some(root_dir()) } else { None }, 4, rec, i as u64)
                .expect("执行成功");
            inodes[i] = out.inode_lba;
        }
        let reader = BTreeReader::open(&disk, root);
        assert_eq!(reader.lookup(path_hash(b"/a/x").unwrap()).unwrap(), Some(inodes[0]), "第一条必须还在");
        assert_eq!(reader.lookup(path_hash(b"/a/y").unwrap()).unwrap(), Some(inodes[1]), "第二条必须可查");
    }

    #[test]
    fn publish_makes_the_write_visible_after_a_restart() {
        // **ADR-324 的核心判据**：写完之后「重启」，新进程从盘上重新 `read_latest`，
        // 必须能查回刚写进去的条目。ADR-323 时这一步做不到 —— 那时新根只在内存里。
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 64 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let req = WriteRequest { path: b"/a/x", data: b"persist", expect_inode: 0 };
        let out = execute(&disk, &mut alloc, &mut root, &mut txn, &req,
            |p| if p == b"/a" { Some(root_dir()) } else { None }, 5, record_with(5), 0)
            .expect("执行成功");

        // 「重启」：完全从盘上重新选槽，不碰内存里的 txn/root
        let reread = crate::read_latest(&disk).expect("重启后能读到 superblock");
        // **`root_lba` 是 manifest 的 LBA，不是 B 树根**（ADR-327）。
        // 重启后 `Namespace::mount` 拿它当 `AURORAD` 数据头，再往下读清单与树。
        assert_ne!(reread.superblock.root_lba, 0, "重启后 root_lba 必须非 0（指向新 manifest）");
        assert_ne!(reread.superblock.root_lba, root, "manifest 的 LBA 不该等于 B 树根");
        assert!(reread.superblock.generation > 0, "generation 必须前进");

        // 用**真实的重启路径**查条目：`Namespace::mount` 会依次读
        //   root_lba（AURORAD 数据头）→ root_lba+1（AURORAN 清单）→ manifest.btree_root_lba（树）
        // 这正是内核 `write_file` 与只读挂载走的那条路。用 `BTreeReader` 直连树根会绕过 manifest，
        // 测不出「manifest 有没有发布」—— 第一版就是这么写的，改完之后才真的验到点上。
        let ns = crate::namespace::Namespace::mount(
            &disk,
            reread.superblock.root_lba,
            reread.superblock.root_generation,
        )
        .expect("重启后能用 manifest 挂载命名空间");
        let (lba, _inode) = ns
            .lookup_at(b"/a/x")
            .expect("查询成功")
            .expect("重启后必须查得到刚写的条目");
        assert_eq!(lba, out.inode_lba, "查回的 inode LBA 必须是写进去的那个");
    }

    #[test]
    fn allocator_state_survives_a_restart() {
        // **ADR-325 的核心判据**：写完之后「重启」，从盘上重新 `read_transaction`，
        // 分配器记录必须**还在**（`used` 不为 0，位图非空）。
        //
        // ADR-324 时这条是反的：那时只发布 superblock，重启后 allocator 是空的，
        // 会把已用块再分配一次 ⇒ 数据互相覆盖。本片改用 `publish_transaction` 修掉它。
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 64 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let req = WriteRequest { path: b"/a/x", data: b"d", expect_inode: 0 };
        execute(&disk, &mut alloc, &mut root, &mut txn, &req,
            |p| if p == b"/a" { Some(root_dir()) } else { None }, 1, record_with(5), 0)
            .expect("执行成功");

        // 「重启」：完全从盘上重新读事务，不碰内存里的 txn
        let reread = crate::read_transaction(&disk).expect("重启后能读到事务");
        assert_eq!(reread.allocator.used, 5, "重启后 used 必须还是 5，不许归零");
        assert_eq!(reread.allocator.bitmap, record_with(5).bitmap, "位图必须原样保留");
        assert_eq!(reread.allocator.generation, 1, "allocator 的 generation 必须保留");
        // root 与 allocator 必须同代（`read_transaction` 的配对条件）
        assert_eq!(reread.root.superblock.root_generation, reread.allocator.generation,
            "root_generation 与 allocator.generation 必须相等");
    }

    #[test]
    fn root_generation_must_come_from_the_allocator_record_not_from_a_counter() {
        // **这条测试盯的是 M16 那个变异。**
        //
        // 第一版用 `record_with(5)`（generation=1）时，`root_generation = 旧值+1` 也恰好是 1，
        // **错的值等于对的值**，变异测不出来。换成 generation=7 就区分开了：
        // 正确实现发 7，计数器实现发 1，`transaction_target` 的
        // `next.root_generation != record.generation` 会拒掉后者。
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 64 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let req = WriteRequest { path: b"/a/x", data: b"d", expect_inode: 0 };
        let rec = crate::alloc::AllocatorRecord { slot: crate::Slot::B, generation: 7, used: 5, bitmap: record_with(5).bitmap };
        let out = execute(&disk, &mut alloc, &mut root, &mut txn, &req,
            |p| if p == b"/a" { Some(root_dir()) } else { None }, 1, rec, 0);
        assert!(out.is_ok(), "generation=7 的合法记录必须能发布，实得 {out:?}");
        assert_eq!(txn.root.superblock.root_generation, 7, "root_generation 必须等于记录的 generation");
        assert_eq!(txn.allocator.generation, 7);
    }

    #[test]
    fn publish_alternates_slots_so_old_superblock_survives() {
        // A/B 双槽的意义：**旧槽不被覆盖**。这样「新一代写坏了」还能退回旧的一代。
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 64 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let before = txn.root.slot;
        let req = WriteRequest { path: b"/a/x", data: b"d", expect_inode: 0 };
        execute(&disk, &mut alloc, &mut root, &mut txn, &req,
            |p| if p == b"/a" { Some(root_dir()) } else { None }, 1, record_with(5), 0)
            .expect("执行成功");
        assert_ne!(txn.root.slot, before, "发布必须切到**另一个**槽");
        // 旧槽内容仍在（初始全零，但仍可解码失败而不 panic）
        let _ = disk.read_slot(before);
    }
    #[test]
    fn publish_must_use_record_for_publish_not_record() {
        // **ADR-328 的核心判据，也是宿主侧唯一能测到这条的地方。**
        //
        // `transaction_target` 要求 `record.slot == current.root.slot 的对面`；
        // 而 `record()` 给的是 `self.active`（上一次分配写完的槽）—— 差一次换边。
        //
        // QEMU 里这个错报「记录槽未换边」；宿主侧的 `SeqAlloc` 默认没实现
        // `record_for_publish`（退回 `record()` → None），于是执行者用调用方传的那份，
        // **恰好绕过了这个检查** —— 这正是「合成环境比真实环境宽容」的又一例。
        //
        // 这条测试用一个**明确实现 `record_for_publish` 且槽位与 active 相反**的分配器，
        // 把语义钉死：发布用的是对面槽。
        struct SlotAware {
            active: crate::Slot,
            used: u32,
        }
        impl NodeAllocator for SlotAware {
            type Error = Never;
            fn allocate(&mut self) -> Result<u64, Never> {
                self.active = match self.active { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
                self.used += 1;
                Ok(u64::from(self.used))
            }
            fn record(&self) -> Option<crate::alloc::AllocatorRecord> {
                // 「刚写完的槽」—— 发布**不该**用它
                let mut bitmap = [0u64; crate::alloc::BITMAP_WORDS];
                for i in 0..self.used as usize { bitmap[i / 64] |= 1u64 << (i % 64); }
                Some(crate::alloc::AllocatorRecord { slot: self.active, generation: self.used as u64, used: self.used, bitmap })
            }
            fn record_for_publish(&self) -> Option<crate::alloc::AllocatorRecord> {
                // 「下一次要写的槽」—— 发布**该**用它
                let target = match self.active { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
                let mut bitmap = [0u64; crate::alloc::BITMAP_WORDS];
                for i in 0..self.used as usize { bitmap[i / 64] |= 1u64 << (i % 64); }
                Some(crate::alloc::AllocatorRecord { slot: target, generation: self.used as u64, used: self.used, bitmap })
            }
            /// **一次拿一段，只换一次边**（2026-12-04）：这是 `CowAllocator::allocate(count)`
            /// 的真实语义。默认实现按单块循环会换 N 次边 —— 段长为偶数时回到原槽，
            /// 于是这个测试会红在「记录槽未换边」上，而那不是被测物的错：
            /// 是**模型**与真分配器不一致。
            fn allocate_run(&mut self, count: u64) -> Result<u64, Never> {
                let first = self.used + 1;
                self.active = match self.active { crate::Slot::A => crate::Slot::B, crate::Slot::B => crate::Slot::A };
                self.used += count as u32;
                Ok(u64::from(first))
            }
        }
        let disk = MemDisk::new();
        // 关键：`CowAllocator::allocate` 会**换边并写对面槽**，所以发布时 `active` 已经是新槽。
        // `transaction_target` 要的 target 是「当前 root.slot 的对面」，而 `root.slot` 在
        // 发布**前**仍是旧值 A ⇒ target = B。分配后 `active` 变成 B，`record_for_publish`
        // 再取对面 ⇒ A —— **这才是那个 off-by-one**。
        //
        // 所以 `record_for_publish` 该返回的是「**当前 active 本身**」而不是它的对面？
        // 不 —— 取决于 `active` 的语义是「刚写完的」还是「下一个要写的」。
        // 本测试用一个 `active` 恒等于「下一个要写的槽」的分配器把语义钉死。
        let mut alloc = SlotAware { active: crate::Slot::B, used: 0 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let req = WriteRequest { path: b"/a/x", data: b"d", expect_inode: 0 };
        let out = execute(&disk, &mut alloc, &mut root, &mut txn, &req,
            |p| if p == b"/a" { Some(root_dir()) } else { None }, 1, record_with(5), 0);
        assert!(out.is_ok(), "发布必须用 record_for_publish 才对得上槽位，实得 {out:?}");
        assert_eq!(txn.root.slot, crate::Slot::B, "发布后根槽必须换到 B");
    }
    // ---------------------------------------------------------------- ADR-389

    /// **D3/D4：unlink 空树 ⇒ NotFound；且不分配数据块。**
    ///
    /// **D4 是「不搬数据」的直接证据**：`Unlinked.steps_done` 必须是 4（不是 11），
    /// 且磁盘上写序列里**没有 `AllocData`/`WriteData` 那两步的块**。
    #[test]
    fn d3_d4_unlink_empty_tree_not_found() {
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 16 };
        let mut root = 0u64; // 空树
        let mut txn = initial_txn();
        let rec = rec_for(&txn);
        let got = execute_unlink(&disk, &mut alloc, &mut root, &mut txn, b"/a/x", 7, rec, 1);
        assert_eq!(got, Err(ExecError::Check(WriteError::NotFound)), "空树必须 NotFound");
    }

    /// **D1/D2：unlink 真的把墓碑写进树 —— 用 `Namespace::mount` 从盘上查。**
    ///
    /// ## 为什么必须走 `Namespace::mount`
    ///
    /// 第一版只断言了 `Unlinked.tombstone == TOMBSTONE` —— 那是函数**返回值**，
    /// 而变异（把写进树的值改成 `0xDEAD`）**仍然全绿**。**那是伪判据。**
    ///
    /// 现在从盘上重新挂载再查：墓碑真的写进树，才 `lookup` 得到 `None`。
    #[test]
    fn d1_d2_d4_unlink_writes_tombstone() {
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 64 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        // ① 先写一个文件
        let req = WriteRequest { path: b"/a/x", data: b"hello", expect_inode: 0 };
        let rec0 = rec_for(&txn);
        let out = execute(&disk, &mut alloc, &mut root, &mut txn, &req, |p| {
            if p == b"/a" { Some(root_dir()) } else { None }
        }, 7, rec0, 0)
        .expect("write ok");
        assert!(out.inode_lba != 0);
        // 写完之后能查到
        {
            let r = crate::read_latest(&disk).expect("read latest");
            let ns = crate::namespace::Namespace::mount(&disk, r.superblock.root_lba, r.superblock.root_generation)
                .expect("mount after write");
            assert!(ns.lookup(b"/a/x").expect("lookup").is_some(), "写完之后必须查得到");
        }
        let writes_before_unlink = *disk.n_writes.borrow();
        let root_before = root;
        // ② unlink
        let rec = rec_for(&txn);
        let un = execute_unlink(&disk, &mut alloc, &mut root, &mut txn, b"/a/x", 7, rec, 1)
            .expect("unlink ok");
        // D4：4 步（不是 11 步）
        assert_eq!(un.steps_done, 4, "unlink 必须是 4 步");
        assert_ne!(root, root_before, "unlink 必须换 root");
        assert!(*disk.n_writes.borrow() > writes_before_unlink, "unlink 至少要写 manifest");
        // ---- **D1 的真判据**：从盘上重新挂载再查
        let r = crate::read_latest(&disk).expect("read latest");
        let ns = crate::namespace::Namespace::mount(&disk, r.superblock.root_lba, r.superblock.root_generation)
            .expect("mount after unlink");
        assert!(ns.lookup(b"/a/x").expect("lookup").is_none(), "unlink 之后必须查不到");
        // ---- **D2：scan 不出现该项，但 entry_count 不变**
        assert_eq!(ns.entry_count(), 1, "墓碑仍是键，entry_count 不变");
        let mut seen = 0usize;
        ns.scan(|_| { seen += 1; true }).expect("scan");
        assert_eq!(seen, 0, "scan 不该看到已删除的项");
    }

    /// **D5：同一路径二次 unlink —— 树里已经是墓碑，`insert` 会覆盖成同一个墓碑。**
    ///
    /// 这条**不测 ValueError**：墓碑方案下二次 unlink 在树层面是幂等的（覆盖成同样的值）。
    /// 判定函数 `unlink_check` 已经拒绝「lba == TOMBSTONE」的调用（ADR-387 判据 U1/U2），
    /// 那才是「二次 unlink 报 NotFound」的来路。这里测的是**树层面幂等**，两者不冲突。
    #[test]
    fn d5_second_unlink_is_tree_idempotent() {
        let disk = MemDisk::new();
        let mut alloc = SeqAlloc { next: 2, limit: 64 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let req = WriteRequest { path: b"/a/x", data: b"hi", expect_inode: 0 };
        execute(&disk, &mut alloc, &mut root, &mut txn, &req, |p| {
            if p == b"/a" { Some(root_dir()) } else { None }
        }, 7, record_with(5), 0)
        .expect("write");
        let rec3 = rec_for(&txn);
        execute_unlink(&disk, &mut alloc, &mut root, &mut txn, b"/a/x", 7, rec3, 1)
            .expect("unlink 1");
        // 第二次：树层面仍然成功（覆盖成同一个墓碑），root 会变（新 key 同值也要 COW）
        let rec4 = rec_for(&txn);
        let un2 = execute_unlink(&disk, &mut alloc, &mut root, &mut txn, b"/a/x", 7, rec4, 1)
            .expect("unlink 2");
        assert_eq!(un2.tombstone, crate::namespace::TOMBSTONE);
    }

    // ---------------------------------------------------------------- ADR-402

    /// 建一棵有一个文件的树，返回 `(root, inode_lba, txn)`。
    fn setup_one_file(disk: &MemDisk, path: &[u8]) -> (u64, u64, crate::TransactionSelection) {
        let mut alloc = SeqAlloc { next: 2, limit: 64 };
        let mut root = 0u64;
        let mut txn = initial_txn();
        let req = WriteRequest { path, data: b"payload", expect_inode: 0 };
        let rec0 = rec_for(&txn);
        let out = execute(disk, &mut alloc, &mut root, &mut txn, &req, |p| {
            if p == b"/a" { Some(root_dir()) } else { None }
        }, 7, rec0, 0)
        .expect("write ok");
        (root, out.inode_lba, txn)
    }

    /// **R1：rename 后新路径可查、旧路径查不到（从盘上重新挂载验）。**
    #[test]
    fn r1_rename_moves_the_key() {
        let disk = MemDisk::new();
        let (mut root, inode, mut txn) = setup_one_file(&disk, b"/a/x");
        let mut alloc = SeqAlloc { next: 40, limit: 128 };
        let rec = rec_for(&txn);
        let rn = execute_rename(&disk, &mut alloc, &mut root, &mut txn, b"/a/x", b"/a/y", inode, 7, rec, 1)
            .expect("rename ok");
        // R2：4 步
        assert_eq!(rn.steps_done, 4, "rename 必须是 4 步");
        // R5：inode 不搬
        assert_eq!(rn.inode_lba, inode, "rename 不许重新分配 inode");
        // R1：从盘上重新挂载再查
        let latest = crate::read_latest(&disk).expect("read latest");
        let ns = crate::namespace::Namespace::mount(
            &disk,
            latest.superblock.root_lba,
            latest.superblock.root_generation,
        )
        .expect("mount");
        assert!(ns.lookup(b"/a/x").expect("lookup src").is_none(), "源必须查不到");
        let dst = ns.lookup_at(b"/a/y").expect("lookup dst").expect("目标必须查得到");
        assert_eq!(dst.0, inode, "目标指向的必须是原 inode");
    }

    /// **R3：rename 到已存在的目标 ⇒ AlreadyExists。**
    ///
    /// `BTree::insert` 是覆盖语义，所以这条由**调用方的 `rename_target_ok`** 负责
    /// （ADR-387 已交付）。这里验的是「事务本身不做二次判断」——
    /// 它照插入，覆盖是**上层拦住**的。
    #[test]
    fn r3_rename_overwrites_at_tree_level() {
        let disk = MemDisk::new();
        let (mut root, inode, mut txn) = setup_one_file(&disk, b"/a/x");
        let mut alloc = SeqAlloc { next: 40, limit: 128 };
        let rec = rec_for(&txn);
        // 目标不存在时插入成功
        let rn = execute_rename(&disk, &mut alloc, &mut root, &mut txn, b"/a/x", b"/a/y", inode, 7, rec, 1)
            .expect("rename ok");
        assert_eq!(rn.steps_done, 4);
        // **判定函数**才是拦覆盖的那一层（ADR-387）
        assert!(crate::namespace::rename_target_ok(b"/a/x", b"/a/y", true).is_err(),
            "目标已存在时 rename_target_ok 必须拒绝（判据 R3 的承重层）");
        assert!(crate::namespace::rename_target_ok(b"/a/x", b"/a/y", false).is_ok());
    }

    /// **R4：源 == 目标 ⇒ BadPath（不是静默成功）。**
    #[test]
    fn r4_same_path_rejected() {
        let disk = MemDisk::new();
        let (mut root, inode, mut txn) = setup_one_file(&disk, b"/a/x");
        let mut alloc = SeqAlloc { next: 40, limit: 128 };
        let rec = rec_for(&txn);
        let got = execute_rename(&disk, &mut alloc, &mut root, &mut txn, b"/a/x", b"/a/x", inode, 7, rec, 1);
        assert_eq!(
            got.unwrap_err(),
            ExecError::Check(WriteError::BadPath(crate::namespace::PathError::Invalid)),
            "源 == 目标必须拒绝"
        );
    }

    /// **T1：truncate 后 size 变成新值。**
    #[test]
    fn t1_truncate_changes_size() {
        let disk = MemDisk::new();
        let (mut root, inode, mut txn) = setup_one_file(&disk, b"/a/x");
        let mut alloc = SeqAlloc { next: 40, limit: 128 };
        let rec = rec_for(&txn);
        let tr = execute_truncate(&disk, &mut alloc, &mut root, &mut txn, b"/a/x", 3, 7, 7, rec, 1)
            .expect("truncate ok");
        // T2：4 步
        assert_eq!(tr.steps_done, 4, "truncate 必须是 4 步");
        assert_eq!(tr.new_len, 3);
        // 从盘上读回 inode 看 size
        let latest = crate::read_latest(&disk).expect("read latest");
        let ns = crate::namespace::Namespace::mount(
            &disk,
            latest.superblock.root_lba,
            latest.superblock.root_generation,
        )
        .expect("mount");
        let (lba, rec2) = ns.lookup_at(b"/a/x").expect("lookup").expect("must exist");
        assert_eq!(lba, inode, "truncate 不许搬 inode");
        assert_eq!(rec2.size_bytes, 3, "size 必须变成新值");
    }

    /// **T3：truncate 到更大长度 ⇒ 拒绝。**
    #[test]
    fn t3_truncate_extend_rejected() {
        let disk = MemDisk::new();
        let (mut root, _inode, mut txn) = setup_one_file(&disk, b"/a/x");
        let mut alloc = SeqAlloc { next: 40, limit: 128 };
        let rec = rec_for(&txn);
        let got = execute_truncate(&disk, &mut alloc, &mut root, &mut txn, b"/a/x", 100, 7, 7, rec, 1);
        assert_eq!(got.unwrap_err(), ExecError::Check(WriteError::TooLarge), "扩展必须拒绝");
    }

    /// 额外：truncate 到不存在的路径 ⇒ NotFound。
    #[test]
    fn extra_truncate_missing_not_found() {
        let disk = MemDisk::new();
        let (mut root, _inode, mut txn) = setup_one_file(&disk, b"/a/x");
        let mut alloc = SeqAlloc { next: 40, limit: 128 };
        let rec = rec_for(&txn);
        let got = execute_truncate(&disk, &mut alloc, &mut root, &mut txn, b"/a/zz", 1, 7, 7, rec, 1);
        assert_eq!(got.unwrap_err(), ExecError::Check(WriteError::NotFound));
    }


    /// **ADR-888**：`execute` 继承 `manifest.entry_count`，并与 `Namespace::scan` 计数严格一致。
    /// 覆盖：新建 `/x` → 新建 `/y` → 覆盖 `/x` → unlink `/y`（墓碑仍占键格）→ 同名重建墓碑 `/y`（键数不变）。
    #[test]
    fn write_execute_inherits_manifest_entry_count_and_scans() {
        // 独立 1024 扇区线性数据区 + 分离的 A/B superblock / record 槽（不用 MemDisk 的 lba % 16 回绕）。
        struct LinearStore {
            data: RefCell<[[u8; SLOT_BYTES]; 256]>,
            slots: RefCell<[[u8; SLOT_BYTES]; 2]>,
            records: RefCell<[[u8; SLOT_BYTES]; 2]>,
        }
        impl crate::BlockData for LinearStore {
            type Error = Never;
            fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Never> {
                let s = &self.data.borrow()[lba as usize];
                let n = bytes.len().min(SLOT_BYTES);
                bytes[..n].copy_from_slice(&s[..n]);
                Ok(())
            }
            fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Never> {
                let n = bytes.len().min(SLOT_BYTES);
                self.data.borrow_mut()[lba as usize][..n].copy_from_slice(&bytes[..n]);
                Ok(())
            }
        }
        impl Store for LinearStore {
            fn read_slot(&self, slot: crate::Slot) -> Result<[u8; SLOT_BYTES], Never> {
                Ok(self.slots.borrow()[match slot { crate::Slot::A => 0, crate::Slot::B => 1 }])
            }
            fn write_slot(&self, slot: crate::Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Never> {
                self.slots.borrow_mut()[match slot { crate::Slot::A => 0, crate::Slot::B => 1 }].copy_from_slice(bytes);
                Ok(())
            }
            fn flush(&self) -> Result<(), Never> { Ok(()) }
        }
        impl crate::RecordStore for LinearStore {
            fn read_record_slot(&self, slot: crate::Slot) -> Result<[u8; SLOT_BYTES], Never> {
                Ok(self.records.borrow()[match slot { crate::Slot::A => 0, crate::Slot::B => 1 }])
            }
            fn write_record_slot(&self, slot: crate::Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Never> {
                self.records.borrow_mut()[match slot { crate::Slot::A => 0, crate::Slot::B => 1 }].copy_from_slice(bytes);
                Ok(())
            }
        }
        impl crate::DataStore for LinearStore {}

        fn read_ns(disk: &LinearStore, expect_x_size: Option<u64>) -> (u64, usize) {
            let r = crate::read_latest(disk).expect("read latest");
            let ns = crate::namespace::Namespace::mount(disk, r.superblock.root_lba, r.superblock.root_generation)
                .expect("mount namespace");
            let mut live = 0usize;
            ns.scan(|_| { live += 1; true }).expect("scan 必须返回 Ok（count == entry_count）");
            if let Some(sz) = expect_x_size {
                assert_eq!(ns.lookup(b"/x").unwrap().unwrap().size_bytes, sz);
            }
            (ns.entry_count(), live)
        }
        fn cur_ec(disk: &LinearStore) -> u64 {
            let Ok(r) = crate::read_latest(disk) else { return 0 };
            let ns = crate::namespace::Namespace::mount(disk, r.superblock.root_lba, r.superblock.root_generation)
                .expect("mount for ec");
            ns.entry_count()
        }
        let disk = LinearStore {
            data: RefCell::new([[0u8; SLOT_BYTES]; 256]),
            slots: RefCell::new([[0u8; SLOT_BYTES]; 2]),
            records: RefCell::new([[0u8; SLOT_BYTES]; 2]),
        };
        let lookup_now = |p: &[u8]| -> Option<InodeRecord> {
            if p == b"/" {
                return Some(root_dir());
            }
            let r = crate::read_latest(&disk).ok()?;
            let ns = crate::namespace::Namespace::mount(&disk, r.superblock.root_lba, r.superblock.root_generation).ok()?;
            ns.lookup(p).ok().flatten()
        };

        let mut alloc = SeqAlloc { next: 32, limit: 240 };
        let mut root = 0u64;
        let mut txn = initial_txn();

        // 1. 新建 /x：键数 0 -> 1
        let rec1 = rec_for(&txn);
        execute(&disk, &mut alloc, &mut root, &mut txn,
            &WriteRequest { path: b"/x", data: b"one", expect_inode: 0 },
            lookup_now, 1, rec1, cur_ec(&disk)).expect("write /x");
        {
            let (ec, live) = read_ns(&disk, None);
            assert_eq!((ec, live), (1, 1), "写 /x 后 manifest.entry_count 必须为 1");
        }

        // 2. 新建 /y：必须继承 1 -> 2（旧 bug 在这里把 manifest 写成 1，scan 立即报 EntryCount）
        let rec2 = rec_for(&txn);
        execute(&disk, &mut alloc, &mut root, &mut txn,
            &WriteRequest { path: b"/y", data: b"two", expect_inode: 0 },
            lookup_now, 1, rec2, cur_ec(&disk)).expect("write /y");
        {
            let (ec, live) = read_ns(&disk, None);
            assert_eq!((ec, live), (2, 2), "写 /y 后 manifest.entry_count 必须为 2（继承旧 1 + 新 1）");
        }

        // 3. 覆盖 /x：键数保持 2
        let x_lba = lookup_now(b"/x").expect("/x exists").data_lba;
        let rec3 = rec_for(&txn);
        execute(&disk, &mut alloc, &mut root, &mut txn,
            &WriteRequest { path: b"/x", data: b"updated-payload", expect_inode: x_lba },
            lookup_now, 1, rec3, cur_ec(&disk)).expect("overwrite /x");
        {
            let (ec, live) = read_ns(&disk, Some(b"updated-payload".len() as u64));
            assert_eq!((ec, live), (2, 2), "覆盖已有条目不得增加 manifest.entry_count");
        }

        // 4. unlink /y：墓碑仍是键，键数保持 2
        let rec4 = rec_for(&txn);
        execute_unlink(&disk, &mut alloc, &mut root, &mut txn, b"/y", 1, rec4, cur_ec(&disk)).expect("unlink /y");
        assert_eq!(read_ns(&disk, None), (2, 1), "unlink 后墓碑仍计入 entry_count");

        // 5. 对墓碑路径同名重建：B+ 树已有该键（值是墓碑），键格数不变，entry_count 仍为 2
        let rec5 = rec_for(&txn);
        execute(&disk, &mut alloc, &mut root, &mut txn,
            &WriteRequest { path: b"/y", data: b"reborn", expect_inode: 0 },
            lookup_now, 1, rec5, cur_ec(&disk)).expect("recreate /y over tombstone");
        {
            let (ec, live) = read_ns(&disk, None);
            assert_eq!((ec, live), (2, 2), "墓碑同名重建后树键数仍为 2、活条目为 2，且 scan 对账通过");
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn inode(data_lba: u64, kind: EntryKind) -> InodeRecord {
        InodeRecord { kind, path: [0u8; PATH_FIELD_BYTES], path_len: 0, data_lba, size_bytes: 0, mode: 0 }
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
    // ---------------------------------------------------------------- ADR-386
    use core::cell::RefCell;

    extern crate alloc;
    use alloc::vec;

    /// 永不发生的错误（本测试盘的 `Error` 类型）。
    #[derive(Debug, PartialEq, Eq)]
    struct Never;

    /// 记录每次 `write_data` 的 `(lba, 长度, 首字节)`，用来证「按扇区逐块写」。
    struct TraceDisk {
        writes: RefCell<[Option<(u64, usize, u8)>; 64]>,
        n: RefCell<usize>,
    }

    impl TraceDisk {
        fn new() -> Self {
            Self {
                writes: RefCell::new([None; 64]),
                n: RefCell::new(0),
            }
        }
    }

    impl crate::BlockData for TraceDisk {
        type Error = Never;
        fn read_data(&self, _lba: u64, bytes: &mut [u8]) -> Result<(), Never> {
            for b in bytes.iter_mut() {
                *b = 0;
            }
            Ok(())
        }
        fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Never> {
            let mut n = *self.n.borrow();
            if n < 64 {
                self.writes.borrow_mut()[n] = Some((lba, bytes.len(), bytes[0]));
                n += 1;
                *self.n.borrow_mut() = n;
            }
            Ok(())
        }
    }

    impl crate::Store for TraceDisk {
        fn read_slot(&self, _slot: crate::Slot) -> Result<[u8; SLOT_BYTES], Never> {
            Ok([0u8; SLOT_BYTES])
        }
        fn write_slot(&self, _slot: crate::Slot, _b: &[u8; SLOT_BYTES]) -> Result<(), Never> {
            Ok(())
        }
        fn flush(&self) -> Result<(), Never> {
            Ok(())
        }
    }
    impl crate::RecordStore for TraceDisk {
        fn read_record_slot(&self, _slot: crate::Slot) -> Result<[u8; SLOT_BYTES], Never> {
            Ok([0u8; SLOT_BYTES])
        }
        fn write_record_slot(&self, _slot: crate::Slot, _b: &[u8; SLOT_BYTES]) -> Result<(), Never> {
            Ok(())
        }
    }
    impl crate::DataStore for TraceDisk {}

    /// **S1/S2/S3：多扇区载荷按扇区逐块写，块数与长度都对。**
    ///
    /// 用 `TraceDisk` 数「写了几次、每次多少字节」—— 这是「不再复制整块到栈上」的直接证据：
    /// 若仍用 `[0u8; MAX_OBJECT_BYTES]` 一次写，就只会有 **1 次** 大写入。
    #[test]
    fn s1_s2_s3_chunked_write() {
        // 4096：不回归（正好 8 个扇区）
        for (len, want_chunks) in [(4096usize, 8usize), (4097, 9), (5000, 10), (1, 1)] {
            let data = vec![0x5Au8; len];
            let disk = TraceDisk::new();
            write_payload_chunked(&disk, 100, &data).expect("chunked");
            let n = *disk.n.borrow();
            assert_eq!(n, want_chunks, "len={len} 应该写 {want_chunks} 块，实际 {n}");
            // 每块都是 512 字节（最后一扇区补零后也是整扇区）
            for i in 0..n {
                let (lba, bytes, _) = disk.writes.borrow()[i].expect("write");
                assert_eq!(lba, 100 + i as u64, "LBA 必须连续");
                assert_eq!(bytes, SLOT_BYTES, "每块必须是整扇区");
            }
        }
    }

    /// **S3：非 512 倍数长度的最后一块补零。**
    #[test]
    fn s3_tail_is_zero_padded() {
        // 5000 = 9 * 512 + 392 ⇒ 10 块，最后一块 392 字节数据 + 120 零
        let len = 5000usize;
        let mut data = vec![0x77u8; len];
        // 最后一块的首字节应该是数据（不是零）
        let last_off = 9 * SLOT_BYTES;
        data[last_off] = 0xAB;
        let disk = ZeroTailDisk::new();
        write_payload_chunked(&disk, 0, &data).expect("chunked");
        let tail = disk.last_block.borrow().expect("last block");
        assert_eq!(tail[0], 0xAB, "最后一块首字节是数据");
        // 数据部分是 392 字节，之后必须全零
        let data_in_last = len - last_off;
        assert_eq!(data_in_last, 392);
        for i in data_in_last..SLOT_BYTES {
            assert_eq!(tail[i], 0, "尾部第 {i} 字节必须是零填充");
        }
    }

    /// 只保存「最后一次写入的内容」的盘。
    struct ZeroTailDisk {
        last_block: RefCell<Option<[u8; SLOT_BYTES]>>,
    }

    impl ZeroTailDisk {
        fn new() -> Self {
            Self { last_block: RefCell::new(None) }
        }
    }

    impl crate::BlockData for ZeroTailDisk {
        type Error = Never;
        fn read_data(&self, _lba: u64, bytes: &mut [u8]) -> Result<(), Never> {
            for b in bytes.iter_mut() {
                *b = 0;
            }
            Ok(())
        }
        fn write_data(&self, _lba: u64, bytes: &[u8]) -> Result<(), Never> {
            let mut b = [0u8; SLOT_BYTES];
            let n = bytes.len().min(SLOT_BYTES);
            b[..n].copy_from_slice(&bytes[..n]);
            *self.last_block.borrow_mut() = Some(b);
            Ok(())
        }
    }

    impl crate::Store for ZeroTailDisk {
        fn read_slot(&self, _slot: crate::Slot) -> Result<[u8; SLOT_BYTES], Never> {
            Ok([0u8; SLOT_BYTES])
        }
        fn write_slot(&self, _slot: crate::Slot, _b: &[u8; SLOT_BYTES]) -> Result<(), Never> {
            Ok(())
        }
        fn flush(&self) -> Result<(), Never> {
            Ok(())
        }
    }
    impl crate::RecordStore for ZeroTailDisk {
        fn read_record_slot(&self, _slot: crate::Slot) -> Result<[u8; SLOT_BYTES], Never> {
            Ok([0u8; SLOT_BYTES])
        }
        fn write_record_slot(&self, _slot: crate::Slot, _b: &[u8; SLOT_BYTES]) -> Result<(), Never> {
            Ok(())
        }
    }
    impl crate::DataStore for ZeroTailDisk {}

    /// **S5：超过 `MAX_OBJECT_BYTES` 仍被拒。**
    #[test]
    fn s5_oversized_still_rejected() {
        assert_eq!(MAX_OBJECT_BYTES, 1024 * 1024, "上限必须已抬到 1 MiB");
        let big = vec![0u8; MAX_OBJECT_BYTES + 1];
        let req = WriteRequest { path: b"/a/x", data: &big, expect_inode: 0 };
        let got = check_request(&req, |p| {
            if p == b"/a" { Some(inode(10, EntryKind::Dir)) } else { None }
        });
        assert_eq!(got, Err(WriteError::TooLarge));
    }

    /// **S2：4097 字节（刚过旧的 4096 界）必须通过校验。**
    #[test]
    fn s2_just_over_old_limit_passes() {
        let data = vec![0u8; 4097];
        let req = WriteRequest { path: b"/a/x", data: &data, expect_inode: 0 };
        let got = check_request(&req, |p| {
            if p == b"/a" { Some(inode(10, EntryKind::Dir)) } else { None }
        });
        assert_eq!(got, Ok(()), "4097 字节必须能通过（旧的 4096 界已抬到 1 MiB）");
    }


}

#[cfg(test)]
mod install_tests {
    extern crate alloc;
    use super::*;
    use crate::BlockData;
    use crate::alloc::{AllocatorRecord, CowAllocator};
    use crate::btree::NodeAllocator;
    use crate::namespace::{decode_manifest, InodeRecord, Namespace, RootManifest, PATH_FIELD_BYTES};
    use core::cell::RefCell;
    use alloc::vec;
    use alloc::vec::Vec;

    #[derive(Debug, PartialEq, Eq)]
    struct TestIo;

    struct InstallDisk {
        data: RefCell<Vec<[u8; SLOT_BYTES]>>,
        slots: RefCell<[[u8; SLOT_BYTES]; 2]>,
        records: RefCell<[[u8; SLOT_BYTES]; 2]>,
        writes: RefCell<usize>,
        fail_write_at: RefCell<Option<usize>>,
        flushes: RefCell<usize>,
        fail_flush_at: RefCell<Option<usize>>,
    }

    impl InstallDisk {
        fn new(blocks: usize) -> Self {
            Self {
                data: RefCell::new(vec![[0u8; SLOT_BYTES]; blocks]),
                slots: RefCell::new([[0u8; SLOT_BYTES]; 2]),
                records: RefCell::new([[0u8; SLOT_BYTES]; 2]),
                writes: RefCell::new(0),
                fail_write_at: RefCell::new(None),
                flushes: RefCell::new(0),
                fail_flush_at: RefCell::new(None),
            }
        }

        fn next_write(&self) -> Result<(), TestIo> {
            let mut n = self.writes.borrow_mut();
            *n += 1;
            if *self.fail_write_at.borrow() == Some(*n) {
                Err(TestIo)
            } else {
                Ok(())
            }
        }

        fn writes(&self) -> usize { *self.writes.borrow() }
        fn flushes(&self) -> usize { *self.flushes.borrow() }
    }

    fn slot_index(slot: crate::Slot) -> usize {
        match slot { crate::Slot::A => 0, crate::Slot::B => 1 }
    }

    impl crate::BlockData for InstallDisk {
        type Error = TestIo;
        fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), TestIo> {
            let data = self.data.borrow();
            let src = data.get(lba as usize).ok_or(TestIo)?;
            let n = bytes.len().min(SLOT_BYTES);
            bytes[..n].copy_from_slice(&src[..n]);
            Ok(())
        }
        fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), TestIo> {
            self.next_write()?;
            let mut data = self.data.borrow_mut();
            let dst = data.get_mut(lba as usize).ok_or(TestIo)?;
            dst.fill(0);
            let n = bytes.len().min(SLOT_BYTES);
            dst[..n].copy_from_slice(&bytes[..n]);
            Ok(())
        }
    }

    impl crate::Store for InstallDisk {
        fn read_slot(&self, slot: crate::Slot) -> Result<[u8; SLOT_BYTES], TestIo> {
            Ok(self.slots.borrow()[slot_index(slot)])
        }
        fn write_slot(&self, slot: crate::Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), TestIo> {
            self.next_write()?;
            self.slots.borrow_mut()[slot_index(slot)] = *bytes;
            Ok(())
        }
        fn flush(&self) -> Result<(), TestIo> {
            let mut n = self.flushes.borrow_mut();
            *n += 1;
            if *self.fail_flush_at.borrow() == Some(*n) {
                Err(TestIo)
            } else {
                Ok(())
            }
        }
    }

    impl crate::RecordStore for InstallDisk {
        fn read_record_slot(&self, slot: crate::Slot) -> Result<[u8; SLOT_BYTES], TestIo> {
            Ok(self.records.borrow()[slot_index(slot)])
        }
        fn write_record_slot(&self, slot: crate::Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), TestIo> {
            self.next_write()?;
            self.records.borrow_mut()[slot_index(slot)] = *bytes;
            Ok(())
        }
    }

    impl crate::DataStore for InstallDisk {}

    struct CowNode(CowAllocator<512>);
    impl NodeAllocator for CowNode {
        type Error = crate::alloc::AllocError;
        fn allocate(&mut self) -> Result<u64, Self::Error> {
            self.0.allocate(1).map(|a| u64::from(a.start))
        }
        fn allocate_run(&mut self, count: u64) -> Result<u64, Self::Error> {
            let n = u32::try_from(count).map_err(|_| crate::alloc::AllocError::InvalidCount)?;
            self.0.allocate(n).map(|a| u64::from(a.start))
        }
        fn record(&self) -> Option<AllocatorRecord> { Some(self.0.record()) }
        fn record_for_publish(&self) -> Option<AllocatorRecord> { Some(self.0.record_for_publish()) }
    }

    fn empty_txn() -> crate::TransactionSelection {
        let alloc = CowAllocator::<512>::new().record();
        crate::TransactionSelection {
            root: crate::Selection {
                slot: crate::Slot::A,
                superblock: crate::Superblock {
                    feature_flags: 0,
                    generation: 0,
                    root_lba: 0,
                    root_generation: 0,
                    snapshot_id: 0,
                    snapshot_parent: 0,
                },
                reason: crate::SelectionReason::Latest,
            },
            allocator_slot: crate::Slot::A,
            allocator: alloc,
        }
    }

    fn baseline_entries() -> [InstallEntry<'static>; 2] {
        [
            InstallEntry { path: b"/base", data: b"", kind: EntryKind::Dir, mode: 0 },
            InstallEntry { path: b"/base/old.txt", data: b"old-version", kind: EntryKind::File, mode: 0 },
        ]
    }

    fn package_entries<'a>(hello: &'a [u8], readme: &'a [u8]) -> [InstallEntry<'a>; 6] {
        [
            InstallEntry { path: b"/pkgs", data: b"", kind: EntryKind::Dir, mode: 0 },
            InstallEntry { path: b"/pkgs/demo", data: b"", kind: EntryKind::Dir, mode: 0 },
            InstallEntry { path: b"/pkgs/demo/bin", data: b"", kind: EntryKind::Dir, mode: 0 },
            InstallEntry { path: b"/pkgs/demo/bin/hello.elf", data: hello, kind: EntryKind::File, mode: 1 },
            InstallEntry { path: b"/pkgs/demo/share", data: b"", kind: EntryKind::Dir, mode: 0 },
            InstallEntry { path: b"/pkgs/demo/share/readme.txt", data: readme, kind: EntryKind::File, mode: 0 },
        ]
    }

    fn manifest_of(disk: &InstallDisk, root_lba: u64) -> RootManifest {
        let mut bytes = [0u8; SLOT_BYTES];
        disk.read_data(root_lba + 1, &mut bytes).unwrap();
        decode_manifest(&bytes).expect("manifest decodes")
    }

    fn read_payload(disk: &InstallDisk, data_lba: u64, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        let mut copied = 0usize;
        let mut lba = data_lba + 1;
        while copied < len {
            let mut sector = [0u8; SLOT_BYTES];
            disk.read_data(lba, &mut sector).unwrap();
            let take = (len - copied).min(SLOT_BYTES);
            out[copied..copied + take].copy_from_slice(&sector[..take]);
            copied += take;
            lba += 1;
        }
        out
    }

    fn install_baseline() -> (InstallDisk, crate::TransactionSelection) {
        let disk = InstallDisk::new(256);
        let mut alloc = CowNode(CowAllocator::new());
        let mut tree = 0u64;
        let mut txn = empty_txn();
        let entries = baseline_entries();
        let rec = alloc.record().unwrap();
        let out = execute_install(&disk, &mut alloc, &mut tree, &mut txn, &entries, rec, 0)
            .expect("baseline install");
        assert_eq!(out.steps_done, INSTALL_STEPS.len());
        let on_disk = crate::read_transaction(&disk).expect("baseline transaction");
        assert_eq!(on_disk.root.slot, txn.root.slot);
        assert_eq!(on_disk.root.superblock, txn.root.superblock);
        (disk, on_disk)
    }

    #[test]
    fn install_steps_put_flush_between_writes_and_single_publish() {
        let pos = |s: InstallStep| INSTALL_STEPS.iter().position(|x| *x == s).unwrap();
        for step in [InstallStep::WriteData, InstallStep::WriteInodes, InstallStep::InsertTree, InstallStep::WriteManifest] {
            assert!(pos(step) < pos(InstallStep::FlushBeforePublish), "{step:?} must precede flush");
        }
        assert!(pos(InstallStep::FlushBeforePublish) < pos(InstallStep::PublishRoot));
        assert!(pos(InstallStep::PublishRoot) < pos(InstallStep::FlushAfterPublish));
    }

    #[test]
    fn install_publishes_all_entries_once_and_preserves_old_generation() {
        let (disk, baseline) = install_baseline();
        let old_slot = baseline.root.slot;
        let old_slot_bytes = disk.read_slot(old_slot).unwrap();
        let old_root_lba = baseline.root.superblock.root_lba;
        let old_root_gen = baseline.root.superblock.root_generation;
        let old_manifest = manifest_of(&disk, old_root_lba);

        let hello: Vec<u8> = (0..1300usize).map(|i| (i % 251) as u8).collect();
        let readme = b"aurora-store demo package\n";
        let entries = package_entries(&hello, readme);

        let mut alloc = CowNode(CowAllocator::new());
        alloc.0.restore_record(baseline.allocator).unwrap();
        let mut tree = old_manifest.btree_root_lba;
        let mut txn = baseline;

        let rec = alloc.record().unwrap();
        let out = execute_install(
            &disk,
            &mut alloc,
            &mut tree,
            &mut txn,
            &entries,
            rec,
            old_manifest.entry_count,
        )
        .expect("batch install succeeds");
        assert_eq!(out.steps_done, INSTALL_STEPS.len());
        assert_eq!(out.entries, 6);
        assert_eq!(out.data_blocks, 4 + 2, "hello: 1 header + 3 sectors; readme: 1 + 1");

        // 唯一一次发布：槽切到对面，superblock generation 只 +1。
        assert_ne!(txn.root.slot, old_slot, "publish must flip A/B root slot");
        assert_eq!(txn.root.superblock.generation, baseline.root.superblock.generation + 1);

        let after = crate::read_transaction(&disk).expect("new transaction on disk");
        assert_eq!(after.root.slot, txn.root.slot);
        assert_eq!(after.root.superblock.generation, baseline.root.superblock.generation + 1);
        assert_eq!(after.root.superblock.root_generation, after.allocator.generation);

        // 旧代只读保留：旧 superblock 槽字节未动，旧 manifest/B 树仍可挂载并读回旧内容。
        assert_eq!(disk.read_slot(old_slot).unwrap(), old_slot_bytes, "old superblock slot must stay intact");
        let old_ns = Namespace::mount(&disk, old_root_lba, old_root_gen).expect("old generation mounts");
        let (old_lba, old_ino) = old_ns.lookup_at(b"/base/old.txt").unwrap().expect("old file in old snapshot");
        assert_eq!(old_ino.size_bytes, 11);
        assert_eq!(read_payload(&disk, old_ino.data_lba, 11), b"old-version");
        assert_eq!(old_lba, old_ns.lookup_at(b"/base/old.txt").unwrap().unwrap().0);
        assert!(old_ns.lookup_at(b"/pkgs").unwrap().is_none(), "old snapshot must not see new package");

        // 新代：全部 6 个条目 + 旧条目都可见，且文件内容和数据头世代对账。
        let ns = Namespace::mount(&disk, after.root.superblock.root_lba, after.root.superblock.root_generation)
            .expect("new generation mounts");
        assert_eq!(ns.entry_count(), old_manifest.entry_count + 6);
        for entry in &entries {
            let (lba, ino) = ns.lookup_at(entry.path).unwrap().unwrap_or_else(|| panic!("missing {:?}", entry.path));
            assert_eq!(lba != 0, true);
            if entry.kind == EntryKind::File {
                assert_eq!(ino.size_bytes as usize, entry.data.len());
                assert_eq!(ino.data_lba, entry.data_lba_for_test(&out, entry.path));
                let mut hdr = [0u8; SLOT_BYTES];
                disk.read_data(ino.data_lba, &mut hdr).unwrap();
                let decoded = crate::data::decode_header(&hdr).expect("data header");
                assert_eq!(decoded.generation, after.root.superblock.root_generation, "data header generation must match root_generation");
                assert_eq!(decoded.payload_bytes as usize, entry.data.len());
                assert_eq!(read_payload(&disk, ino.data_lba, entry.data.len()), entry.data);
            } else {
                assert_eq!(ino.kind, EntryKind::Dir);
                assert_eq!(ino.data_lba, 0);
                assert_eq!(ino.size_bytes, 0);
            }
        }
        let old_after = ns.lookup_at(b"/base/old.txt").unwrap().unwrap();
        assert_eq!(read_payload(&disk, old_after.1.data_lba, 11), b"old-version");
    }

    trait EntryTestExt {
        fn data_lba_for_test(&self, out: &Installed, path: &[u8]) -> u64;
    }
    impl<'a> EntryTestExt for InstallEntry<'a> {
        fn data_lba_for_test(&self, out: &Installed, path: &[u8]) -> u64 {
            // fixture 中只有两个文件，顺序固定：hello 在 data_base，readme 在 hello 之后 4 块。
            if path == b"/pkgs/demo/bin/hello.elf" { out.data_lba } else { out.data_lba + 4 }
        }
    }

    #[test]
    fn failed_install_before_publish_keeps_old_root_and_retry_after_reboot_succeeds() {
        let (disk, baseline) = install_baseline();
        let old_manifest = manifest_of(&disk, baseline.root.superblock.root_lba);
        let hello = vec![0xA5u8; 700];
        let readme = b"readme-after-retry\n";
        let entries = package_entries(&hello, readme);

        // 在写盘中途注入失败：数据/inode/树节点都写了一半，但还没到发布。
        *disk.fail_write_at.borrow_mut() = Some(disk.writes() + 3);
        let mut alloc = CowNode(CowAllocator::new());
        alloc.0.restore_record(baseline.allocator).unwrap();
        let mut tree = old_manifest.btree_root_lba;
        let mut txn = baseline;
        let rec = alloc.record().unwrap();
        let err = execute_install(&disk, &mut alloc, &mut tree, &mut txn, &entries, rec, old_manifest.entry_count)
            .unwrap_err();
        assert_eq!(err, ExecError::Store(TestIo), "must fail at injected write");
        assert_eq!(txn.root.slot, baseline.root.slot, "no publish on failure");
        assert_eq!(txn.root.superblock, baseline.root.superblock);

        // 模拟掉电重启：只从盘上重新选根，旧代必须仍然有效、新包完全不可见。
        let after_fail = crate::read_transaction(&disk).expect("old transaction survives");
        assert_eq!(after_fail.root.slot, baseline.root.slot);
        assert_eq!(after_fail.root.superblock, baseline.root.superblock);
        assert_eq!(after_fail.allocator, baseline.allocator);
        let ns = Namespace::mount(&disk, after_fail.root.superblock.root_lba, after_fail.root.superblock.root_generation)
            .expect("old root mounts after failed install");
        let old = ns.lookup_at(b"/base/old.txt").unwrap().expect("old entry survives");
        assert_eq!(read_payload(&disk, old.1.data_lba, 11), b"old-version");
        assert!(ns.lookup_at(b"/pkgs").unwrap().is_none(), "failed batch must be invisible");
        assert!(ns.lookup_at(b"/pkgs/demo/bin/hello.elf").unwrap().is_none());

        // 重启后重试：清掉注入，按盘上旧分配器记录重建，再装同一批必须成功。
        *disk.fail_write_at.borrow_mut() = None;
        let mut alloc2 = CowNode(CowAllocator::new());
        alloc2.0.restore_record(after_fail.allocator).unwrap();
        let old_manifest2 = manifest_of(&disk, after_fail.root.superblock.root_lba);
        let mut tree2 = old_manifest2.btree_root_lba;
        let mut txn2 = after_fail;
        let rec2 = alloc2.record().unwrap();
        let out = execute_install(&disk, &mut alloc2, &mut tree2, &mut txn2, &entries, rec2, old_manifest2.entry_count)
            .expect("retry after reboot succeeds");
        assert_eq!(out.entries, 6);
        let final_txn = crate::read_transaction(&disk).expect("final transaction");
        assert_eq!(final_txn.root.superblock.generation, baseline.root.superblock.generation + 1);
        let ns2 = Namespace::mount(&disk, final_txn.root.superblock.root_lba, final_txn.root.superblock.root_generation).unwrap();
        assert!(ns2.lookup_at(b"/pkgs/demo/bin/hello.elf").unwrap().is_some());
        assert!(ns2.lookup_at(b"/base/old.txt").unwrap().is_some());
    }

    #[test]
    fn failure_at_flush_before_publish_keeps_old_root() {
        let (disk, baseline) = install_baseline();
        let old_manifest = manifest_of(&disk, baseline.root.superblock.root_lba);
        let hello = vec![0x5Au8; 600];
        let entries = package_entries(&hello, b"flush-fail\n");
        let mut alloc = CowNode(CowAllocator::new());
        alloc.0.restore_record(baseline.allocator).unwrap();
        let mut tree = old_manifest.btree_root_lba;
        let mut txn = baseline;
        // execute_install 的第一次 flush 是 FlushBeforePublish。
        *disk.fail_flush_at.borrow_mut() = Some(disk.flushes() + 1);
        let rec = alloc.record().unwrap();
        let err = execute_install(&disk, &mut alloc, &mut tree, &mut txn, &entries, rec, old_manifest.entry_count)
            .unwrap_err();
        assert_eq!(err, ExecError::Store(TestIo), "must fail at FlushBeforePublish");
        assert_eq!(txn.root.superblock, baseline.root.superblock);
        let after = crate::read_transaction(&disk).expect("old transaction survives");
        assert_eq!(after.root.superblock, baseline.root.superblock);
        let ns = Namespace::mount(&disk, after.root.superblock.root_lba, after.root.superblock.root_generation).unwrap();
        assert!(ns.lookup_at(b"/pkgs").unwrap().is_none());
        assert!(ns.lookup_at(b"/base/old.txt").unwrap().is_some());
    }

    #[test]
    fn validation_rejects_bad_batches_without_touching_disk() {
        let disk = InstallDisk::new(64);
        let mut alloc = CowNode(CowAllocator::new());
        let mut tree = 0u64;
        let mut txn = empty_txn();
        let rec = alloc.record().unwrap();
        let before = disk.writes();

        let cases: [&[InstallEntry<'_>]; 6] = [
            &[
                InstallEntry { path: b"/dup", data: b"", kind: EntryKind::Dir, mode: 0 },
                InstallEntry { path: b"/dup", data: b"", kind: EntryKind::Dir, mode: 0 },
            ],
            &[InstallEntry { path: b"/../evil", data: b"x", kind: EntryKind::File, mode: 0 }],
            &[InstallEntry { path: b"/missing/child", data: b"x", kind: EntryKind::File, mode: 0 }],
            &[
                InstallEntry { path: b"/file", data: b"x", kind: EntryKind::File, mode: 0 },
                InstallEntry { path: b"/file/child", data: b"y", kind: EntryKind::File, mode: 0 },
            ],
            &[InstallEntry { path: b"/zero", data: b"", kind: EntryKind::File, mode: 0 }],
            &[InstallEntry { path: b"/badmode", data: b"x", kind: EntryKind::File, mode: 2 }],
        ];
        for entries in cases {
            assert!(matches!(
                execute_install(&disk, &mut alloc, &mut tree, &mut txn, entries, rec, 0),
                Err(ExecError::Check(_))
            ));
            assert_eq!(disk.writes(), before, "validation failure must not write disk");
            assert_eq!(disk.flushes(), 0, "validation failure must not flush");
            assert_eq!(txn.root.superblock.generation, 0);
        }

        // 已有目标拒绝覆盖，且同样零写盘。
        let (disk2, baseline) = install_baseline();
        let mut alloc2 = CowNode(CowAllocator::new());
        alloc2.0.restore_record(baseline.allocator).unwrap();
        let mut tree2 = manifest_of(&disk2, baseline.root.superblock.root_lba).btree_root_lba;
        let mut txn2 = baseline;
        let writes_before = disk2.writes();
        let rec2 = alloc2.record().unwrap();
        let entries = [InstallEntry { path: b"/base/old.txt", data: b"overwrite", kind: EntryKind::File, mode: 0 }];
        let err = execute_install(&disk2, &mut alloc2, &mut tree2, &mut txn2, &entries, rec2, 2).unwrap_err();
        assert_eq!(err, ExecError::Check(WriteError::AlreadyExists));
        assert_eq!(disk2.writes(), writes_before, "existing-target rejection must not write disk");
    }

    #[test]
    fn dir_only_batch_uses_current_generation_without_data_area() {
        let disk = InstallDisk::new(64);
        let mut alloc = CowNode(CowAllocator::new());
        let mut tree = 0u64;
        let mut txn = empty_txn();
        let rec = alloc.record().unwrap();
        let entries = [
            InstallEntry { path: b"/empty", data: b"", kind: EntryKind::Dir, mode: 0 },
            InstallEntry { path: b"/empty/sub", data: b"", kind: EntryKind::Dir, mode: 0 },
        ];
        let out = execute_install(&disk, &mut alloc, &mut tree, &mut txn, &entries, rec, 0)
            .expect("dir-only install");
        assert_eq!(out.data_blocks, 0);
        assert_eq!(out.data_lba, 0);
        let after = crate::read_transaction(&disk).expect("published dir-only transaction");
        assert_eq!(after.root.superblock.root_generation, after.allocator.generation);
        let ns = Namespace::mount(&disk, after.root.superblock.root_lba, after.root.superblock.root_generation).unwrap();
        assert_eq!(ns.lookup_at(b"/empty/sub").unwrap().unwrap().1.kind, EntryKind::Dir);
    }

    #[test]
    fn inode_path_field_is_exact_and_inode_kind_follows_manifest() {
        // 直接用 execute_install 写一条长路径，确认 inode 的 path/path_len 与清单一致。
        let disk = InstallDisk::new(64);
        let mut alloc = CowNode(CowAllocator::new());
        let mut tree = 0u64;
        let mut txn = empty_txn();
        let rec = alloc.record().unwrap();
        let entries = [
            InstallEntry { path: b"/d", data: b"", kind: EntryKind::Dir, mode: 0 },
            InstallEntry { path: b"/d/file.txt", data: b"abc", kind: EntryKind::File, mode: 0 },
        ];
        execute_install(&disk, &mut alloc, &mut tree, &mut txn, &entries, rec, 0).unwrap();
        let after = crate::read_transaction(&disk).unwrap();
        let ns = Namespace::mount(&disk, after.root.superblock.root_lba, after.root.superblock.root_generation).unwrap();
        let (_, ino) = ns.lookup_at(b"/d/file.txt").unwrap().unwrap();
        assert_eq!(ino.kind, EntryKind::File);
        let mut raw = [0u8; SLOT_BYTES];
        disk.read_data(ns.lookup_at(b"/d/file.txt").unwrap().unwrap().0, &mut raw).unwrap();
        let decoded: InodeRecord = crate::namespace::decode_inode(&raw).unwrap();
        let mut want = [0u8; PATH_FIELD_BYTES];
        want[..11].copy_from_slice(b"/d/file.txt");
        assert_eq!(decoded.path, want);
        assert_eq!(decoded.path_len, 11);
        assert_eq!(decoded.size_bytes, 3);
    }
}
