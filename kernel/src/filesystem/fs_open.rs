//! FS-03：FAT32 多级真卷单根与 StatV1/DirentV1 的固定记录布局（ADR-108 / ADR-109）。
//!
//! 这一层**不依赖 capability 句柄表**，避免 `storage -> capability` 新增一条产品依赖边。
//! 它只做挂载、路径解析、打开游标和 ABI 记录编码；授予句柄与提交游标由 user 调度层编排。
//! 记录布局在这里写一份，`user/fileprobe` 再独立读一份；两台仪器共同核对偏移与魔数。
//!
//! ADR-109 把挂载根从卷A（只有根目录一层）换成了 `tools/make_fat32_deep.py` 现算的那块卷：
//! 多级 `lookup`、跨两簇的目录、子目录里的 LFN、以及**首簇高半非零的三级文件**在卷A 上
//! 一个形状都没有，挂在那里等于"用例里写着三级路径、盘上根本没有"。

use core::sync::atomic::{AtomicU8, Ordering};

use crate::filesystem::vfs::AhciDisk;
use crate::filesystem::vfs_ro::{self, DirState, Entry, NodeError, ReadOnlyFs, VfsError, VfsNode};

/// 挂载口。口号与 `tools/aurora.py` 的 `FS_OPEN_PORTS` 各写一份，由 `check-fat32-ports` 对账。
pub const PORT: u8 = 5;

/// `/` 这一项的**运行期根**（0 = 用 [`PORT`] 的默认值 5）。A3（ADR-131）在起命令解释器
/// 之前 `set_port(3)` 把 `/` 换到卷A（根目录有 HELLO.ELF）。与 `/w` 无关：可写挂载的表项
/// 自带口号，不受它影响。
///
/// **单写者**（boot 期编排一次，此后只读）、单字节、无并发窗口；约定"只允许在任何 VFS
/// 句柄创建之前调用"（句柄里存的是解析后的口号）。
///
/// ADR-760 第二十四片：原来是 `static mut ROOT_PORT: u8` + 两处 volatile 读写。
/// `volatile` 把"别优化掉"说清楚了，却把"这块内存有人写"说成了一件需要 `unsafe` 的事。
/// 换成 `AtomicU8` 之后两条约束都在类型里：写走 `store`、读走 `load`，
/// 而且它再也不能被 `&mut` 别名。
static ROOT_PORT: AtomicU8 = AtomicU8::new(0);

/// 当前 `/` 的根口号。
#[must_use]
pub fn port() -> u8 {
    // 唯一写者 `set_port` 在任何用户任务之前跑完，之后整机只读。
    let p = ROOT_PORT.load(Ordering::Relaxed);
    if p == 0 { PORT } else { p }
}

/// 切 `/` 的根（见 [`port`] 的约定）。
pub fn set_port(p: u8) {
    // 同上——唯一写者、单字节、跑在任何用户任务之前。
    ROOT_PORT.store(p, Ordering::Relaxed);
}
pub const OPEN_READ_ONLY: u64 = 0;
/// ADR-111 决策 1（2026-11-17 裁决）：写意图。**只在 `fs-rw` 档有意义**——调用方把这类 open
/// 路由到可写卷；本模块的 `open()`（只读根）拿到它当场拒。
pub const OPEN_WRITE: u64 = 1;

pub const STAT_MAGIC: u32 = 0x5346_5541; // "AUFS"
pub const STAT_RECORD_LEN: u16 = 48;
pub const STAT_VERSION: u8 = 1;
pub const STAT_KIND_FILE: u8 = 1;
pub const STAT_KIND_DIR: u8 = 2;
pub const STAT_KIND_ROOT: u8 = 3;
pub const STAT_FLAG_LONG_TRUNCATED: u8 = 1;

pub const DIRENT_MAGIC: u32 = 0x4446_5541; // "AUFD"
pub const DIRENT_RECORD_LEN: u16 = 512;
pub const DIRENT_VERSION: u8 = 1;
pub const DIRENT_KIND_FILE: u8 = 1;
pub const DIRENT_KIND_DIR: u8 = 2;
pub const DIRENT_FLAG_LONG_TRUNCATED: u8 = 1;
pub const AURORA_BACKEND_FLAG: u8 = 0x80;

static DISK: AhciDisk = AhciDisk { port: PORT };

/// open 成功后、进入句柄表之前的一份状态。`port` 由挂载表决定（ADR-114）：
/// 调用方按它授句柄，不要再自己从 flags 推一个口——那会让"路径落在哪个根"有两份答案。
#[derive(Debug, Clone, Copy)]
pub enum Opened {
    File { port: u8, cursor: vfs_ro::ReadCursor, stat: Entry },
    Dir { port: u8, state: DirState, stat: Entry },
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    AuroraFile { port: u8, cursor: crate::filesystem::aurorafs::AuroraCursor, stat: crate::filesystem::aurorafs::AuroraEntry },
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    AuroraDir { port: u8, state: crate::filesystem::aurorafs::AuroraDirState, stat: crate::filesystem::aurorafs::AuroraEntry },
}

/// 产品句柄路径的三层打开结果；旧 `Opened` 保留给 exec 与既有测试。
#[derive(Debug, Clone, Copy)]
pub enum OpenedNode {
    File { port: u8, cursor: vfs_ro::ReadCursor, stat: Entry, node: VfsNode },
    Dir { port: u8, state: DirState, stat: Entry, node: VfsNode },
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    AuroraFile { port: u8, cursor: crate::filesystem::aurorafs::AuroraCursor, stat: crate::filesystem::aurorafs::AuroraEntry },
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    AuroraDir { port: u8, state: crate::filesystem::aurorafs::AuroraDirState, stat: crate::filesystem::aurorafs::AuroraEntry },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountBackend {
    Fat,
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    Aurora,
}

/// 一个挂载点：`prefix` 是命名空间里的前缀，`writable` 决定写意图能不能在这儿过。
#[derive(Debug, Clone, Copy)]
pub struct MountEntry {
    pub prefix: &'static str,
    pub port: u8,
    pub writable: bool,
    pub backend: MountBackend,
}

/// 静态挂载表（ADR-114）：最长前缀先匹配。`/` 是只读根（口 5）；
/// `/w` 是可写卷（口 4），只在 `fs-rw` 档存在。
#[cfg(all(feature = "fs-rw", feature = "aurorafs-ro"))]
pub const MOUNTS: &[MountEntry] = &[
    MountEntry { prefix: "/w", port: crate::filesystem::fs_rw::PORT, writable: true, backend: MountBackend::Fat },
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    MountEntry { prefix: "/aurora", port: crate::filesystem::aurorafs::PORT, writable: false, backend: MountBackend::Aurora },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];
#[cfg(all(feature = "aurorafs-ro", not(feature = "fs-rw")))]
pub const MOUNTS: &[MountEntry] = &[
    MountEntry { prefix: "/aurora", port: crate::filesystem::aurorafs::PORT, writable: false, backend: MountBackend::Aurora },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];
#[cfg(all(feature = "fs-rw", not(feature = "aurorafs-ro")))]
pub const MOUNTS: &[MountEntry] = &[
    MountEntry { prefix: "/w", port: crate::filesystem::fs_rw::PORT, writable: true, backend: MountBackend::Fat },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];
/// ADR-329：`aurorafs-rw` 档 —— `/aurora` **可写**。
///
/// 这是产品路径第一次允许写 AuroraFS。它与 `aurorafs-ro` 互斥：
/// 同一份镜像不能既按只读挂载又按可写挂载（那会让「写拒绝」那条判定失去意义）。
#[cfg(feature = "aurorafs-rw")]
pub const MOUNTS: &[MountEntry] = &[
    MountEntry { prefix: "/aurora", port: crate::filesystem::aurorafs::PORT, writable: true, backend: MountBackend::Aurora },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];
#[cfg(not(any(feature = "aurorafs-ro", feature = "aurorafs-rw", feature = "fs-rw")))]
pub const MOUNTS: &[MountEntry] = &[MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat }];

/// 把绝对路径解析成（挂载点，去掉前缀后的路径）。不跨根拼接：一个路径只落一个根。
fn resolve(path: &str) -> Result<(&'static MountEntry, &str), VfsError> {
    if !path.starts_with('/') {
        return Err(VfsError::BadPath);
    }
    let mut best: Option<(&'static MountEntry, &str)> = None;
    for m in MOUNTS {
        let sub = if m.prefix == "/" {
            Some(path)
        } else if path == m.prefix {
            Some("/")
        } else {
            path.strip_prefix(m.prefix).filter(|rest| rest.starts_with('/'))
        };
        if let Some(sub) = sub {
            if best.map_or(true, |(b, _)| m.prefix.len() > b.prefix.len()) {
                best = Some((m, sub));
            }
        }
    }
    best.ok_or(VfsError::BadPath)
}

// 每口一份 `'static` 盘描述：`mount()` 的返回把盘借进去，不能按口号临时构造。
static DISK_DEEP: AhciDisk = AhciDisk { port: PORT };
static DISK_SMALL: AhciDisk = AhciDisk { port: 3 };

fn disk() -> &'static AhciDisk {
    if port() == 3 { &DISK_SMALL } else { &DISK_DEEP }
}

pub fn mount() -> Result<ReadOnlyFs<'static>, VfsError> {
    ReadOnlyFs::mount(disk())
}

fn open_on(port: u8, path: &str, flags: u64) -> Result<Opened, VfsError> {
    let disk = AhciDisk { port };
    let fs = ReadOnlyFs::mount_cached(&disk)?;
    let stat = fs.lookup(path)?;
    if stat.is_dir() {
        // 写意图打在目录上没有意义（创建/截断是另一刀）。
        if flags == OPEN_WRITE {
            return Err(VfsError::BadFlags);
        }
        let state = DirState::new(&fs.bpb(), &stat)?;
        Ok(Opened::Dir { port, state, stat })
    } else {
        let cursor = fs.open(&stat)?;
        Ok(Opened::File { port, cursor, stat })
    }
}

/// 按挂载表打开。`flags`：0 = 读意图；1 = 写意图（只允许落在可写挂载上）；
/// 其余位 ⇒ `BadFlags`（对用户 `-15`）。写意图打在目录上同样 `BadFlags`。
pub fn open(path: &str, flags: u64) -> Result<Opened, VfsError> {
    if flags != OPEN_READ_ONLY && flags != OPEN_WRITE {
        return Err(VfsError::BadFlags);
    }
    let (m, sub) = resolve(path)?;
    if flags == OPEN_WRITE && !m.writable {
        return Err(VfsError::BadFlags);
    }
    // `/` 是运行期根（`set_port` 换的就是它）；其余表项用自己登记的口号。
    let port = if m.prefix == "/" { self::port() } else { m.port };
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    if m.backend == MountBackend::Aurora {
        let disk = AhciDisk { port: m.port };
        return match crate::filesystem::aurorafs::open(&disk, m.port, sub) {
            Ok(crate::filesystem::aurorafs::AuroraOpened::File { cursor, stat }) =>
                Ok(Opened::AuroraFile { port: m.port, cursor, stat }),
            Ok(crate::filesystem::aurorafs::AuroraOpened::Dir { state, stat }) =>
                Ok(Opened::AuroraDir { port: m.port, state, stat }),
            Err(error) => Err(error),
        };
    }
    open_on(port, sub, flags)
}

fn close_node_checked(node: &VfsNode) {
    if !vfs_ro::close_node(node) {
        crate::log_fatal!("fs-open: close_node 失败 vol={:#x} cluster={}", node.vol, node.cluster);
    }
}

/// 产品 open：一次解析同时拿三层节点与 Entry，后续构造失败归还 inode 引用。
pub fn open_node_product(path: &str, flags: u64) -> Result<OpenedNode, NodeError> {
    if flags != OPEN_READ_ONLY && flags != OPEN_WRITE {
        return Err(NodeError::Vfs(VfsError::BadFlags));
    }
    let (m, sub) = resolve(path).map_err(NodeError::Vfs)?;
    if flags == OPEN_WRITE && !m.writable {
        return Err(NodeError::Vfs(VfsError::BadFlags));
    }
    let port = if m.prefix == "/" { self::port() } else { m.port };
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    if m.backend == MountBackend::Aurora {
        let disk = AhciDisk { port: m.port };
        // **ADR-336：写意图先建条目，再走只读打开。**
        //
        // 数据由后续 `write`（23 号）追加进 `aurorafs_writebuf` 的缓冲，`close` 时整份提交。
        // 但**条目必须在打开时就存在** —— `open` 会去 B 树里查这条路径，
        // 文件还不存在就返回 `NotFound`。所以这里先写一份**空条目**（1 字节占位），
        // 让 `open` 能查到；真正的数据在 `close` 时覆盖它。
        //
        // **这仍不是完整的用户态写**：`write` 只进缓冲，`close` 才落盘。
        // 但行为是自洽的（打开能成功、close 会提交），不是半成品。
        #[cfg(feature = "aurorafs-rw")]
        if flags == OPEN_WRITE {
            // **只在"查不到"时才建占位**（2026-12-04 修）。
            //
            // `write_file` 的语义是"新建"：路径已存在就回 `ExecError::Check(AlreadyExists)`。
            // 旧实现无条件建占位，于是**第二次写打开同一个文件必然失败** ——
            // 实测 `run-21624`：`aurorafs-write: 校验失败 AlreadyExists` →
            // `fs-open: aurora 建占位条目失败` → 23 号拿不到句柄。
            // 那是"写一次就再也写不开"的形状，比没有写还坏。
            //
            // 改法：先 `lookup`，没有才建；有就跳过（覆盖语义本来就由 `close` 的提交负责）。
            // 占位仍然是 1 字节：`encode_header` 拒绝空载荷（`DataError::Empty`）。
            // **ADR-388：一次调用，不探测。**
            //
            // 旧实现是「先 `open` 探测，再 `write_file` 建占位」—— 两步之间不原子，且有三个问题：
            //
            // ① SMP 下探测与提交之间可能被抢占，另一核同时建同名文件 ⇒ 两边都判「不存在」；
            // ② **`matches!(open(..), Ok(_))` 把 `Err(Io)` 也判成「不存在」**，
            //    于是真正的 IO 错误被掩盖成一个创建尝试（这条最坏）；
            // ③ 失败只压成 `VfsError::Aurora`，上层看不出是「已存在」还是「盘坏了」。
            //
            // `write_file` 本来就支持 `expect_inode`：`AlreadyExists` 表示「已经有了」，
            // 那是**正常情况**（覆盖语义由 close 的提交负责），不是失败。
            // 其它错误才是真失败，且原因直接来自 `WriteError`。
            match crate::filesystem::aurorafs::write_file(&disk, sub, b"\0") {
                crate::filesystem::aurorafs::WriteOutcome::Ok { .. } => {}
                // **已存在 = 正常的覆盖意图**，不重建、不报错。
                crate::filesystem::aurorafs::WriteOutcome::Check(
                    host_aurorafs::write::WriteError::AlreadyExists,
                ) => {}
                other => {
                    // **ADR-388 判据 A4**：归因必须能区分「校验/发布/IO/无空间」，
                    // 不许压成一个泛化的 `Aurora` —— 那会让排查退化成猜。
                    crate::log_info!(
                        "fs-open: aurora 建占位条目失败 path={} 原因={}",
                        sub,
                        match other {
                            crate::filesystem::aurorafs::WriteOutcome::Check(_) => "校验",
                            crate::filesystem::aurorafs::WriteOutcome::Publish => "发布",
                            crate::filesystem::aurorafs::WriteOutcome::Io(_) => "IO",
                            crate::filesystem::aurorafs::WriteOutcome::NoSpace => "无空间",
                            crate::filesystem::aurorafs::WriteOutcome::Ok { .. } => "?",
                        }
                    );
                    return Err(NodeError::Vfs(VfsError::Aurora));
                }
            }
        }
        return match crate::filesystem::aurorafs::open(&disk, m.port, sub) {
            Ok(crate::filesystem::aurorafs::AuroraOpened::File { cursor, stat }) =>
                Ok(OpenedNode::AuroraFile { port: m.port, cursor, stat }),
            Ok(crate::filesystem::aurorafs::AuroraOpened::Dir { state, stat }) =>
                Ok(OpenedNode::AuroraDir { port: m.port, state, stat }),
            Err(error) => {
                crate::log_info!("fs-open: aurora 打开失败 sub={} err={:?}", sub, error);
                Err(NodeError::Vfs(error))
            }
        };
    }
    let disk = AhciDisk { port };
    let fs = ReadOnlyFs::mount_cached(&disk).map_err(NodeError::Vfs)?;
    let (node, stat) = vfs_ro::open_node_entry(&disk, &fs.bpb(), sub, !m.writable)?;
    if stat.is_dir() {
        if flags == OPEN_WRITE {
            close_node_checked(&node);
            return Err(NodeError::Vfs(VfsError::BadFlags));
        }
        match DirState::new(&fs.bpb(), &stat) {
            Ok(state) => Ok(OpenedNode::Dir { port, state, stat, node }),
            Err(e) => {
                close_node_checked(&node);
                Err(NodeError::Vfs(e))
            }
        }
    } else {
        match fs.open(&stat) {
            Ok(cursor) => Ok(OpenedNode::File { port, cursor, stat, node }),
            Err(e) => {
                close_node_checked(&node);
                Err(NodeError::Vfs(e))
            }
        }
    }
}

pub fn stat_record(e: &Entry) -> [u8; 48] {
    let mut b = [0u8; 48];
    put_u32(&mut b, 0, STAT_MAGIC);
    put_u16(&mut b, 4, STAT_RECORD_LEN);
    b[6] = STAT_VERSION;
    b[7] = if e.is_root { STAT_KIND_ROOT } else if e.is_dir() { STAT_KIND_DIR } else { STAT_KIND_FILE };
    put_u32(&mut b, 8, e.size);
    b[12] = e.attr;
    b[13] = e.name().len() as u8;
    put_u16(&mut b, 14, e.long_len() as u16);
    put_u32(&mut b, 16, e.first_cluster);
    put_u32(&mut b, 20, e.entries_seen);
    put_u32(&mut b, 24, e.lfn_entries);
    put_u32(&mut b, 28, e.lfn_bad);
    put_u16(&mut b, 32, e.create_time);
    put_u16(&mut b, 34, e.create_date);
    put_u16(&mut b, 36, e.access_date);
    put_u16(&mut b, 38, e.write_time);
    put_u16(&mut b, 40, e.write_date);
    b[42] = e.create_tenths;
    if e.long_truncated {
        b[43] |= STAT_FLAG_LONG_TRUNCATED;
    }
    b
}

pub fn dirent_record(e: &Entry) -> [u8; 512] {
    let mut b = [0u8; 512];
    put_u32(&mut b, 0, DIRENT_MAGIC);
    put_u16(&mut b, 4, DIRENT_RECORD_LEN);
    b[6] = DIRENT_VERSION;
    b[7] = if e.is_dir() { DIRENT_KIND_DIR } else { DIRENT_KIND_FILE };
    b[8] = e.name().len() as u8;
    put_u16(&mut b, 10, e.long_len() as u16);
    b[12] = e.attr;
    if e.long_truncated {
        b[13] |= DIRENT_FLAG_LONG_TRUNCATED;
    }
    put_u32(&mut b, 16, e.size);
    put_u32(&mut b, 20, e.first_cluster);
    put_u16(&mut b, 24, e.create_time);
    put_u16(&mut b, 26, e.create_date);
    put_u16(&mut b, 28, e.access_date);
    put_u16(&mut b, 30, e.write_time);
    put_u16(&mut b, 32, e.write_date);
    put_u32(&mut b, 36, e.entries_seen);
    put_u32(&mut b, 40, e.lfn_entries);
    put_u32(&mut b, 44, e.lfn_bad);
    b[48..48 + e.name().len()].copy_from_slice(e.name());
    let l = e.long_len();
    b[64..64 + l].copy_from_slice(&e.long_name().unwrap_or(b"")[..l]);
    b
}

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
pub fn aurora_stat_record(entry: &crate::filesystem::aurorafs::AuroraEntry) -> [u8; 48] {
    let mut record = [0u8; 48];
    put_u32(&mut record, 0, STAT_MAGIC);
    put_u16(&mut record, 4, STAT_RECORD_LEN);
    record[6] = STAT_VERSION;
    record[7] = if entry.path() == Ok("/") {
        STAT_KIND_ROOT
    } else if entry.is_dir {
        STAT_KIND_DIR
    } else {
        STAT_KIND_FILE
    };
    put_u32(&mut record, 8, entry.size);
    record[12] = AURORA_BACKEND_FLAG | if entry.is_dir { 0x10 } else { 0 };
    record[13] = entry.path_len as u8;
    record[43] = AURORA_BACKEND_FLAG;
    record
}

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
pub fn aurora_dirent_record(entry: &crate::filesystem::aurorafs::AuroraEntry) -> [u8; 512] {
    let mut record = [0u8; 512];
    put_u32(&mut record, 0, DIRENT_MAGIC);
    put_u16(&mut record, 4, DIRENT_RECORD_LEN);
    record[6] = DIRENT_VERSION;
    record[7] = if entry.is_dir { DIRENT_KIND_DIR } else { DIRENT_KIND_FILE };
    let name = entry.basename();
    let short_len = name.len().min(12);
    let long_len = if name.len() > short_len { name.len() } else { 0 };
    record[8] = short_len as u8;
    put_u16(&mut record, 10, long_len as u16);
    record[12] = AURORA_BACKEND_FLAG | if entry.is_dir { 0x10 } else { 0 };
    record[13] = AURORA_BACKEND_FLAG;
    put_u32(&mut record, 16, entry.size);
    record[48..48 + short_len].copy_from_slice(&name[..short_len]);
    if long_len != 0 {
        record[64..64 + long_len].copy_from_slice(&name[..long_len]);
    }
    record
}

fn put_u16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
