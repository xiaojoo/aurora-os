//! FS-03：FAT32 多级真卷单根与 StatV1/DirentV1 的固定记录布局（ADR-108 / ADR-109）。
//!
//! 这一层**不依赖 capability 句柄表**，避免 `storage -> capability` 新增一条产品依赖边。
//! 它只做挂载、路径解析、打开游标和 ABI 记录编码；授予句柄与提交游标由 user 调度层编排。
//! 记录布局在这里写一份，`user/fileprobe` 再独立读一份；两台仪器共同核对偏移与魔数。
//!
//! ADR-109 把挂载根从卷A（只有根目录一层）换成了 `tools/make_fat32_deep.py` 现算的那块卷：
//! 多级 `lookup`、跨两簇的目录、子目录里的 LFN、以及**首簇高半非零的三级文件**在卷A 上
//! 一个形状都没有，挂在那里等于"用例里写着三级路径、盘上根本没有"。

use core::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};

use crate::filesystem::root_arg::{RootFsType, RootSelector};
use crate::filesystem::vfs::{AhciDisk, Block, Partition, PartitionView};
use crate::filesystem::vfs_ro::{self, DirState, Entry, NodeError, ReadOnlyFs, VfsError, VfsNode};

/// 挂载口。口号与 `tools/aurora.py` 的 `FS_OPEN_PORTS` 各写一份，由 `check-fat32-ports` 对账。
pub const PORT: u8 = 5;

/// `/` 这一项的**运行期根**（未设置时用 [`PORT`] 的默认值 5）。A3（ADR-131）在起命令解释器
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
///
/// ADR-895 S3.1：**0 不再当"未设置"哨兵**——引导盘就在 AHCI 口 0 上，`root=PARTUUID`
/// 把根绑到口 0 的分区时，`set_port(0)` 若被 0 哨兵吞掉，`port()` 会静默回默认口 5，
/// 分区根在 `rootfstype` 那一步就绑飞（实测 P1 冷启动红）。"未设置"改由独立的
/// `ROOT_PORT_SET` 标志位表达（与 `ROOT_HAS_PART` 同一手法）。
static ROOT_PORT: AtomicU8 = AtomicU8::new(0);
static ROOT_PORT_SET: AtomicU8 = AtomicU8::new(0);

/// 当前 `/` 的根口号。
#[must_use]
pub fn port() -> u8 {
    // 唯一写者 `set_port` 在任何用户任务之前跑完，之后整机只读。
    if ROOT_PORT_SET.load(Ordering::Relaxed) == 0 { PORT } else { ROOT_PORT.load(Ordering::Relaxed) }
}

/// 切 `/` 的根（见 [`port`] 的约定）。
pub fn set_port(p: u8) {
    // 同上——唯一写者、单字节、跑在任何用户任务之前。
    ROOT_PORT.store(p, Ordering::Relaxed);
    ROOT_PORT_SET.store(1, Ordering::Release);
}

// ADR-883：运行期根的分区区间（仅当根是某 GPT 分区而非整盘 FAT32 时非 None）。
// 与 ROOT_PORT 同一单写者契约：在任何 VFS 句柄创建之前写；测试用例结束负责恢复。
static ROOT_PART_BASE: AtomicU64 = AtomicU64::new(0);
static ROOT_PART_LAST: AtomicU64 = AtomicU64::new(0);
static ROOT_HAS_PART: AtomicU8 = AtomicU8::new(0);

/// 当前 `/` 是否绑定在某个 GPT 分区视图上；`None` 表示整盘模式（既有行为）。
#[must_use]
pub fn root_part() -> Option<Partition> {
    if ROOT_HAS_PART.load(Ordering::Acquire) == 0 {
        return None;
    }
    Some(Partition {
        base: ROOT_PART_BASE.load(Ordering::Relaxed),
        last: ROOT_PART_LAST.load(Ordering::Relaxed),
    })
}

/// 设置或清除 `/` 的分区视图区间（boot 期单写者；ktest 结束后用保存的旧值恢复）。
pub fn set_root_part(p: Option<Partition>) {
    match p {
        None => ROOT_HAS_PART.store(0, Ordering::Release),
        Some(pt) => {
            ROOT_PART_BASE.store(pt.base, Ordering::Relaxed);
            ROOT_PART_LAST.store(pt.last, Ordering::Relaxed);
            ROOT_HAS_PART.store(1, Ordering::Release);
        }
    }
}
static ROOT_AURORA: AtomicU8 = AtomicU8::new(0);

/// 当前 `/` 根是否已切换为 AuroraFS 可写后端（ADR-885 S1.3，默认 false = FAT 零变化）。
#[must_use]
pub fn root_is_aurora() -> bool {
    ROOT_AURORA.load(Ordering::Acquire) == 1
}

/// Aurora 块后端在运行期根端口上的分区视图（整盘根返回 None）。
pub fn root_block_part_for(port: u8) -> Option<Partition> {
    if root_is_aurora() && port == self::port() { root_part() } else { None }
}

/// 应用 `rootfstype=` 根后端选择（必须在任何 VFS 句柄创建之前调用）。
/// - `None` / `Some(Fat)`：保持 FAT 根（清 0，零变化）；
/// - `Some(Aurora)`：仅 `aurorafs-rw` 档、无 `root=PARTUUID` 分区区间、且目标口为有效 AuroraFS 卷时启用；
///   其余一律 fail-closed（绝不静默退回 FAT 根）。
pub fn apply_root_fstype(ft: Option<RootFsType>) -> RootApply {
    match ft {
        None | Some(RootFsType::Fat) => {
            ROOT_AURORA.store(0, Ordering::Release);
            RootApply::Default
        }
        Some(RootFsType::Aurora) => apply_root_fstype_aurora(),
    }
}

#[cfg(not(feature = "aurorafs-rw"))]
fn apply_root_fstype_aurora() -> RootApply {
    ROOT_AURORA.store(0, Ordering::Release);
    crate::log_warn!("rootfstype: aurorafs 需要 aurorafs-rw 特性档，fail-closed");
    fail_closed_root(RootFailReason::BadArgument)
}

#[cfg(feature = "aurorafs-rw")]
fn apply_root_fstype_aurora() -> RootApply {
    ROOT_AURORA.store(0, Ordering::Release);
    // ADR-895 S3.1：GPT 分区 AuroraFS 根解禁（原 §4.1 fail-closed）。分区根经
    // PartitionView 在分区内 LBA 探测超级块（复用 ADR-883 分区视图，不改 AuroraFS
    // 格式）。运行期根的块视图链（resolve 的 m.part → Opened/票/ObjRef 的 part）
    // 与本函数同片接通，读/写/seek/exec 全按同一区间走。
    let part = root_part();
    let mut target_port = self::port();
    // 整盘根且未显式 root=（仍是默认 FAT 根口 PORT）：切到 AuroraFS 默认盘。
    // 分区根（root=PARTUUID 已解析出口与区间）保持已解析的口，不切换。
    if part.is_none() && target_port == PORT {
        target_port = crate::filesystem::aurorafs::PORT;
    }
    let ok: Result<bool, ()> = with_block(target_port, part, |b| Ok(crate::filesystem::aurorafs::probe_aurorafs_volume(b)));
    match ok {
        Ok(true) => {
            set_port(target_port);
            set_root_part(part);
            ROOT_AURORA.store(1, Ordering::Release);
            crate::log_info!("rootfstype: aurora root active port={} part={:?} (可写根，FAT 根卷不改动)", target_port, part);
            RootApply::Applied { port: target_port, part, vol_bytes: 0 }
        }
        _ => {
            // 判据锚点（verify_aurora_root.py R3）：前缀短语与解禁前逐字一致，
            // 分区信息追加在句尾，不插在短语中间。
            crate::log_warn!("rootfstype: port={} 非有效 AuroraFS 卷，fail-closed 不回退 FAT（part={:?}）", target_port, part);
            fail_closed_root(RootFailReason::NotAuroraFs)
        }
    }
}

pub fn boot_root_fstype_cmdline(cmdline: Option<&[u8]>) -> RootApply {
    let bytes = cmdline.unwrap_or(&[]);
    match crate::filesystem::root_arg::parse_root_fstype(bytes) {
        Ok(ft) => apply_root_fstype(ft),
        Err(err) => {
            crate::log_warn!("rootfstype: 参数解析失败 err={:?}，fail-closed", err);
            fail_closed_root(RootFailReason::BadArgument)
        }
    }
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
    File { port: u8, part: Option<Partition>, cursor: vfs_ro::ReadCursor, stat: Entry },
    Dir { port: u8, part: Option<Partition>, state: DirState, stat: Entry },
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    AuroraFile { port: u8, part: Option<Partition>, cursor: crate::filesystem::aurorafs::AuroraCursor, stat: crate::filesystem::aurorafs::AuroraEntry },
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    AuroraDir { port: u8, part: Option<Partition>, state: crate::filesystem::aurorafs::AuroraDirState, stat: crate::filesystem::aurorafs::AuroraEntry },
    /// ADR-890：合成节点只携带路径（ns + 去前缀子路径），节点解析在 capability/sched 层。
    /// storage 不引用内容层 proc_dev（环基线约束，见 ADR-890 §二）；ns 用字面量 0/1，
    /// 与 proc_dev::NS_PROC/NS_DEV 两份声明，ktest 经真实 syscall 对账。
    #[cfg(feature = "proc-dev")]
    Synth { ns: u8, sub: [u8; 32], len: u8 },
}

/// 产品句柄路径的三层打开结果；旧 `Opened` 保留给 exec 与既有测试。
/// ADR-892：`mgen` = 动态挂载项世代（0 = 静态挂载）；open 成功后计数校验用。
#[derive(Debug, Clone, Copy)]
pub enum OpenedNode {
    File { port: u8, part: Option<Partition>, cursor: vfs_ro::ReadCursor, stat: Entry, node: VfsNode, mgen: u32 },
    Dir { port: u8, part: Option<Partition>, state: DirState, stat: Entry, node: VfsNode, mgen: u32 },
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    AuroraFile { port: u8, part: Option<Partition>, cursor: crate::filesystem::aurorafs::AuroraCursor, stat: crate::filesystem::aurorafs::AuroraEntry, mgen: u32 },
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    AuroraDir { port: u8, part: Option<Partition>, state: crate::filesystem::aurorafs::AuroraDirState, stat: crate::filesystem::aurorafs::AuroraEntry, mgen: u32 },
    /// ADR-890：同 `Opened::Synth`（产品路径）。
    #[cfg(feature = "proc-dev")]
    Synth { ns: u8, sub: [u8; 32], len: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountBackend {
    Fat,
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    Aurora,
    /// ADR-890：内核合成后端（不发块 IO，port 恒 0）。
    #[cfg(feature = "proc-dev")]
    Synthetic,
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
    MountEntry { prefix: "/w", port: 4, writable: true, backend: MountBackend::Fat },
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    MountEntry { prefix: "/aurora", port: crate::filesystem::aurorafs::PORT, writable: false, backend: MountBackend::Aurora },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/proc", port: 0, writable: false, backend: MountBackend::Synthetic },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/dev", port: 0, writable: true, backend: MountBackend::Synthetic },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];
#[cfg(all(feature = "aurorafs-ro", not(feature = "fs-rw")))]
pub const MOUNTS: &[MountEntry] = &[
    MountEntry { prefix: "/aurora", port: crate::filesystem::aurorafs::PORT, writable: false, backend: MountBackend::Aurora },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/proc", port: 0, writable: false, backend: MountBackend::Synthetic },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/dev", port: 0, writable: true, backend: MountBackend::Synthetic },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];
#[cfg(all(feature = "fs-rw", feature = "aurorafs-rw"))]
pub const MOUNTS: &[MountEntry] = &[
    MountEntry { prefix: "/aurora", port: crate::filesystem::aurorafs::PORT, writable: true, backend: MountBackend::Aurora },
    MountEntry { prefix: "/w", port: 4, writable: true, backend: MountBackend::Fat },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/proc", port: 0, writable: false, backend: MountBackend::Synthetic },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/dev", port: 0, writable: true, backend: MountBackend::Synthetic },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];
#[cfg(all(feature = "fs-rw", not(feature = "aurorafs-ro"), not(feature = "aurorafs-rw")))]
pub const MOUNTS: &[MountEntry] = &[
    MountEntry { prefix: "/w", port: 4, writable: true, backend: MountBackend::Fat },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/proc", port: 0, writable: false, backend: MountBackend::Synthetic },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/dev", port: 0, writable: true, backend: MountBackend::Synthetic },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];
/// ADR-329：`aurorafs-rw` 档 —— `/aurora` **可写**。
///
/// 这是产品路径第一次允许写 AuroraFS。它与 `aurorafs-ro` 互斥：
/// 同一份镜像不能既按只读挂载又按可写挂载（那会让「写拒绝」那条判定失去意义）。
#[cfg(all(feature = "aurorafs-rw", not(feature = "fs-rw")))]
pub const MOUNTS: &[MountEntry] = &[
    MountEntry { prefix: "/aurora", port: crate::filesystem::aurorafs::PORT, writable: true, backend: MountBackend::Aurora },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/proc", port: 0, writable: false, backend: MountBackend::Synthetic },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/dev", port: 0, writable: true, backend: MountBackend::Synthetic },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];
#[cfg(not(any(feature = "aurorafs-ro", feature = "aurorafs-rw", feature = "fs-rw")))]
pub const MOUNTS: &[MountEntry] = &[
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/proc", port: 0, writable: false, backend: MountBackend::Synthetic },
    #[cfg(feature = "proc-dev")]
    MountEntry { prefix: "/dev", port: 0, writable: true, backend: MountBackend::Synthetic },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];

// ===================== ADR-892：动态挂载表（S2.2，mount 特性档） =====================

/// 动态挂载槽数（D9：16 槽定长静态表，零堆）。
#[cfg(feature = "mount")]
pub const MOUNT_DYN_SLOTS: usize = 16;

/// 挂载操作错误（user 层映 ABI 码）。
#[cfg(feature = "mount")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountError {
    /// 参数非法（fstype/flags/路径形状/遮蔽保护）→ -15
    BadArgument,
    /// 源卷或目标路径不存在 → -2
    NotFound,
    /// 重复挂载或同卷双挂 → -21
    Exists,
    /// 满表 → -6
    Exhausted,
    /// 有开句柄 / 计数校验失败 → -16
    Busy,
    /// 探盘失败 → -7
    Io,
    /// 目标不是目录 → -11
    NotDir,
}

#[cfg(feature = "mount")]
#[derive(Debug, Clone, Copy)]
struct DynMount {
    used: bool,
    prefix: [u8; 32],
    plen: u8,
    port: u8,
    part: Option<Partition>,
    writable: bool,
    backend: MountBackend,
    gen: u32,
    opens: u32,
    root_override: bool,
}

#[cfg(feature = "mount")]
impl DynMount {
    const EMPTY: Self = Self {
        used: false, prefix: [0; 32], plen: 0, port: 0, part: None,
        writable: false, backend: MountBackend::Fat, gen: 0, opens: 0, root_override: false,
    };
}

/// 动态挂载表。**叶子锁**（RANK_MOUNT_TABLE=33）：临界区只读/写表项与开计数，
/// 不探盘、不取别的锁、不让出；与 HANDLE(35) 从不嵌套（open 计数在 HANDLE 锁外顺序取）。
#[cfg(feature = "mount")]
static DYN: crate::sync::IrqSpinLock<[DynMount; MOUNT_DYN_SLOTS]> =
    crate::sync::IrqSpinLock::new(crate::sync::RANK_MOUNT_TABLE, [DynMount::EMPTY; MOUNT_DYN_SLOTS]);

/// 单调世代（跨槽不复用，open 计数校验用）。
#[cfg(feature = "mount")]
static DYN_GEN: AtomicU32 = AtomicU32::new(1);

#[cfg(feature = "mount")]
fn same_part(a: Option<Partition>, b: Option<Partition>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.base == y.base && x.last == y.last,
        _ => false,
    }
}

/// 挂载点形状：绝对、2..=32 字节、可打印 ASCII、无尾斜杠、无空组件。
#[cfg(feature = "mount")]
fn valid_mount_point(p: &str) -> bool {
    let b = p.as_bytes();
    if b.len() < 2 || b.len() > 32 || b[0] != b'/' || b[b.len() - 1] == b'/' {
        return false;
    }
    let mut prev_slash = false;
    for &c in b {
        if !(0x20..0x7f).contains(&c) {
            return false;
        }
        if c == b'/' {
            if prev_slash {
                return false;
            }
            prev_slash = true;
        } else {
            prev_slash = false;
        }
    }
    true
}

/// D5：禁止遮蔽的静态/内核前缀。
#[cfg(feature = "mount")]
fn protected_prefix(p: &str) -> bool {
    p == "/" || p == "/proc" || p == "/dev" || p == "/w" || p == "/aurora"
        || p.starts_with("/proc/") || p.starts_with("/dev/")
}

/// mount(110)：source 卷标识 → 探盘魔数双重校验 → target 现有目录 → 插表。
/// 探盘与 target 校验全在 DYN 锁外（AHCI 外层秩<4 硬约束，ADR-248）。
#[cfg(feature = "mount")]
pub fn mount_volume(source: &[u8], target: &str, fstype: &str, flags: u64) -> Result<(), MountError> {
    if flags & !1 != 0 {
        return Err(MountError::BadArgument);
    }
    let rdonly = flags & 1 != 0;
    let backend = match fstype {
        "fat32" => MountBackend::Fat,
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        "aurorafs" => MountBackend::Aurora,
        _ => return Err(MountError::BadArgument),
    };
    if !valid_mount_point(target) || protected_prefix(target) {
        return Err(MountError::BadArgument);
    }
    let mut cmdbuf = [0u8; 96];
    if source.is_empty() || source.len() + 5 > cmdbuf.len() {
        return Err(MountError::BadArgument);
    }
    cmdbuf[..5].copy_from_slice(b"root=");
    cmdbuf[5..5 + source.len()].copy_from_slice(source);
    let sel = crate::filesystem::root_arg::parse(&cmdbuf[..5 + source.len()])
        .map_err(|_| MountError::BadArgument)?;
    let (ports, n) = crate::driver::ahci::online_running_ports();
    let (port, part, _vb) = scan_volume(&sel, &ports[..n]).map_err(|_| MountError::NotFound)?;
    let probe: Result<bool, ()> = with_block(port, part, |b| match backend {
        MountBackend::Fat => Ok(ReadOnlyFs::mount(b).is_ok()),
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        MountBackend::Aurora => Ok(crate::filesystem::aurorafs::probe_aurorafs_volume(b)),
        #[cfg(feature = "proc-dev")]
        MountBackend::Synthetic => Ok(false),
    });
    if !matches!(probe, Ok(true)) {
        return Err(MountError::BadArgument);
    }
    match open_node_product(target, OPEN_READ_ONLY) {
        Ok(OpenedNode::Dir { node, .. }) => close_node_checked(&node),
        Ok(OpenedNode::File { node, .. }) => {
            close_node_checked(&node);
            return Err(MountError::NotDir);
        }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Ok(OpenedNode::AuroraDir { .. }) => {}
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Ok(OpenedNode::AuroraFile { .. }) => return Err(MountError::NotDir),
        #[cfg(feature = "proc-dev")]
        Ok(OpenedNode::Synth { .. }) => return Err(MountError::NotDir),
        Err(_) => return Err(MountError::NotFound),
    }
    let writable = !rdonly && match backend {
        MountBackend::Fat => cfg!(feature = "fs-rw"),
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        MountBackend::Aurora => cfg!(feature = "aurorafs-rw"),
        #[cfg(feature = "proc-dev")]
        MountBackend::Synthetic => false,
    };
    let mut g = DYN.lock();
    let t = g.get();
    for d in t.iter() {
        if !d.used {
            continue;
        }
        if d.plen as usize == target.len() && &d.prefix[..target.len()] == target.as_bytes() {
            return Err(MountError::Exists);
        }
        if d.port == port && same_part(d.part, part) {
            return Err(MountError::Exists);
        }
    }
    let Some(slot) = t.iter_mut().find(|d| !d.used) else {
        return Err(MountError::Exhausted);
    };
    let gen = DYN_GEN.fetch_add(1, Ordering::Relaxed);
    let mut prefix = [0u8; 32];
    prefix[..target.len()].copy_from_slice(target.as_bytes());
    *slot = DynMount {
        used: true, prefix, plen: target.len() as u8, port, part,
        writable, backend, gen, opens: 0, root_override: false,
    };
    crate::log_info!("mount: ok target={} port={} has_part={} writable={} gen={}",
        target, port, part.is_some(), writable, gen);
    Ok(())
}

/// umount2(111)：有开句柄拒卸（-16）；根覆盖项不可卸（须先 switch_root 回去）。
#[cfg(feature = "mount")]
pub fn umount_volume(target: &str) -> Result<(), MountError> {
    if !valid_mount_point(target) {
        return Err(MountError::BadArgument);
    }
    let mut g = DYN.lock();
    let t = g.get();
    let Some(slot) = t.iter_mut().find(|d| {
        d.used && d.plen as usize == target.len() && &d.prefix[..target.len()] == target.as_bytes()
    }) else {
        return Err(MountError::NotFound);
    };
    if slot.root_override {
        return Err(MountError::BadArgument);
    }
    if slot.opens > 0 {
        return Err(MountError::Busy);
    }
    slot.used = false;
    crate::log_info!("umount: ok target={}", target);
    Ok(())
}

/// switch_root(112)：new_root 须为动态挂载点；put_old 须为其下现有目录。
/// 一次持锁完成：put_old 建项指向旧根；new_root 项变为根覆盖（prefix "/"）。
/// 不自动 exec；既有句柄持 port/part 不受影响。
#[cfg(feature = "mount")]
pub fn switch_root_volume(new_root: &str, put_old: &str) -> Result<(), MountError> {
    if !valid_mount_point(new_root) || !valid_mount_point(put_old) {
        return Err(MountError::BadArgument);
    }
    let Some(rel) = put_old.strip_prefix(new_root).and_then(|r| r.strip_prefix('/')) else {
        return Err(MountError::BadArgument);
    };
    if rel.is_empty() {
        return Err(MountError::BadArgument);
    }
    match open_node_product(put_old, OPEN_READ_ONLY) {
        Ok(OpenedNode::Dir { node, .. }) => close_node_checked(&node),
        Ok(OpenedNode::File { node, .. }) => {
            close_node_checked(&node);
            return Err(MountError::NotDir);
        }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Ok(OpenedNode::AuroraDir { .. }) => {}
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Ok(OpenedNode::AuroraFile { .. }) => return Err(MountError::NotDir),
        #[cfg(feature = "proc-dev")]
        Ok(OpenedNode::Synth { .. }) => return Err(MountError::NotDir),
        Err(_) => return Err(MountError::NotFound),
    }
    let mut g = DYN.lock();
    let t = g.get();
    let (old_port, old_part, old_backend, old_writable) = match t.iter().find(|d| d.used && d.root_override) {
        Some(d) => (d.port, d.part, d.backend, d.writable),
        None => {
            #[allow(unused_mut)]
            let mut backend = MountBackend::Fat;
            #[allow(unused_mut)]
            let mut writable = false;
            #[cfg(feature = "aurorafs-rw")]
            if root_is_aurora() {
                backend = MountBackend::Aurora;
                writable = true;
            }
            (self::port(), self::root_part(), backend, writable)
        }
    };
    let is_nr = |d: &DynMount| {
        d.used && !d.root_override && d.plen as usize == new_root.len()
            && &d.prefix[..new_root.len()] == new_root.as_bytes()
    };
    let Some(nr) = t.iter_mut().find(|d| is_nr(d)) else {
        return Err(MountError::NotFound);
    };
    let nport = nr.port;
    let Some(free) = t.iter_mut().find(|d| !d.used) else {
        return Err(MountError::Exhausted);
    };
    let gen = DYN_GEN.fetch_add(1, Ordering::Relaxed);
    let mut prefix = [0u8; 32];
    prefix[..put_old.len()].copy_from_slice(put_old.as_bytes());
    *free = DynMount {
        used: true, prefix, plen: put_old.len() as u8, port: old_port, part: old_part,
        writable: old_writable, backend: old_backend, gen, opens: 0, root_override: false,
    };
    let Some(nr2) = t.iter_mut().find(|d| is_nr(d)) else {
        return Err(MountError::NotFound);
    };
    nr2.prefix = [0u8; 32];
    nr2.prefix[0] = b'/';
    nr2.plen = 1;
    nr2.root_override = true;
    crate::log_info!("switch_root: ok new_root={} put_old={} port={}", new_root, put_old, nport);
    Ok(())
}

/// 清空动态挂载表（仅测试隔离用）。
///
/// `t_mount_ns` 的 switch_root 序列会留下一个 `prefix="/"` 的 root_override 项；
/// 若不清理，后续依赖静态根选择器（`root_part` / `apply_root_selector` 失败关闭）的
/// 用例会被动态根覆盖绕过。仅在 ktest 结束/开始时调用。
#[cfg(feature = "mount")]
pub fn mount_reset_for_test() {
    let mut g = DYN.lock();
    for d in g.get().iter_mut() {
        *d = DynMount::EMPTY;
    }
}

/// open 成功后的计数校验（mgen≠0 时）：动态项仍 Active 且 gen 相符才增；
/// 否则 open 必须失败（umount 已删项）。与 umount 同锁串行化，无竞态窗口。
#[cfg(feature = "mount")]
pub fn mount_open_inc(port: u8, part: Option<Partition>, mgen: u32) -> Result<(), MountError> {
    if mgen == 0 {
        return Ok(());
    }
    let mut g = DYN.lock();
    let t = g.get();
    let Some(d) = t.iter_mut().find(|d| d.used && d.gen == mgen && d.port == port && same_part(d.part, part)) else {
        return Err(MountError::Busy);
    };
    d.opens = d.opens.saturating_add(1);
    Ok(())
}

/// dup 计数（按卷；原句柄已计数≥1，umount 必 Busy，无竞态）。
#[cfg(feature = "mount")]
pub fn mount_open_inc_vol(port: u8, part: Option<Partition>) {
    let mut g = DYN.lock();
    for d in g.get().iter_mut() {
        if d.used && d.port == port && same_part(d.part, part) {
            d.opens = d.opens.saturating_add(1);
        }
    }
}

/// close/revoke/release_proc_table 计数减（HANDLE 锁外顺序取 33）。
#[cfg(feature = "mount")]
pub fn mount_open_dec(port: u8, part: Option<Partition>) {
    let mut g = DYN.lock();
    for d in g.get().iter_mut() {
        if d.used && d.port == port && same_part(d.part, part) {
            d.opens = d.opens.saturating_sub(1);
        }
    }
}

/// 判据用：持 DYN 再取 DYN 必须被锁序闸拒（lock_checked 回 None）。
/// 重入负样本的无 L4 形态；真重入（lock()）升 L4 由变异档证。
#[cfg(feature = "mount")]
pub fn mount_lock_reentry_guard() -> bool {
    let g = DYN.lock();
    let rejected = DYN.lock_checked().is_none();
    drop(g);
    rejected
}

/// 判据用：某卷当前开计数（无动态项回 0）。
#[cfg(feature = "mount")]
pub fn mount_opens_for(port: u8, part: Option<Partition>) -> u32 {
    let mut g = DYN.lock();
    g.get().iter().find(|d| d.used && d.port == port && same_part(d.part, part)).map_or(0, |d| d.opens)
}

/// ADR-892：resolve 结果快照（Copy）。静态项 mgen=0；动态项携带表项 gen。
/// port/part 已折入运行期根（`/` 与 `/w`）与 aurorafs 根覆盖——调用方直接用，不再二次推导。
#[derive(Debug, Clone, Copy)]
pub struct ResolvedMount {
    pub prefix: [u8; 32],
    pub prefix_len: usize,
    pub port: u8,
    pub part: Option<Partition>,
    pub writable: bool,
    pub backend: MountBackend,
    pub mgen: u32,
}

/// 把绝对路径解析成（挂载快照，去掉前缀后的路径）。不跨根拼接：一个路径只落一个根。
/// ADR-892：静态表 + 动态表合并最长前缀；同长时 root_override 胜静态 `/`。
fn resolve(path: &str) -> Result<(ResolvedMount, &str), VfsError> {
    if !path.starts_with('/') {
        return Err(VfsError::BadPath);
    }
    let mut best: Option<(ResolvedMount, &str)> = None;
    for m in MOUNTS {
        let sub = if m.prefix == "/" {
            Some(path)
        } else if path == m.prefix {
            Some("/")
        } else {
            path.strip_prefix(m.prefix).filter(|rest| rest.starts_with('/'))
        };
        if let Some(sub) = sub {
            let mut rm = ResolvedMount {
                prefix: [0u8; 32],
                prefix_len: m.prefix.len(),
                port: m.port,
                part: None,
                writable: m.writable,
                backend: m.backend,
                mgen: 0,
            };
            rm.prefix[..m.prefix.len()].copy_from_slice(m.prefix.as_bytes());
            // 运行期根间接（ADR-114/883/884 语义原样保留）
            if m.prefix == "/" {
                rm.port = self::port();
                rm.part = self::root_part();
                #[cfg(feature = "aurorafs-rw")]
                if root_is_aurora() {
                    rm.writable = true;
                    rm.backend = MountBackend::Aurora;
                }
            } else if m.prefix == "/w" {
                rm.port = self::w_port();
                rm.part = self::w_part();
            }
            if best.as_ref().map_or(true, |(b, _)| rm.prefix_len > b.prefix_len) {
                best = Some((rm, sub));
            }
        }
    }
    #[cfg(feature = "mount")]
    {
        let mut g = DYN.lock();
        for d in g.get().iter() {
            if !d.used {
                continue;
            }
            let plen = d.plen as usize;
            let Ok(pref) = core::str::from_utf8(&d.prefix[..plen]) else { continue };
            let sub = if pref == "/" {
                Some(path)
            } else if path == pref {
                Some("/")
            } else {
                path.strip_prefix(pref).filter(|rest| rest.starts_with('/'))
            };
            if let Some(sub) = sub {
                let rm = ResolvedMount {
                    prefix: d.prefix,
                    prefix_len: plen,
                    port: d.port,
                    part: d.part,
                    writable: d.writable,
                    backend: d.backend,
                    mgen: d.gen,
                };
                let wins = best.as_ref().map_or(true, |(b, _)| {
                    plen > b.prefix_len || (plen == b.prefix_len && d.root_override)
                });
                if wins {
                    best = Some((rm, sub));
                }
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

/// 在当前运行期 `/` 根块视图（整盘或分区）上执行闭包（供 usage、桌面快照等与 `fs_open` 同一根）。
/// 纯路径映射：把 VFS 路径映射到 AuroraFS 挂载点的 `(port, part, 卷内 sub 路径)`。
/// 非 Aurora 挂载点路径返回 `NsError::Unsupported`；长度超 255 返回 `TooLong`。
/// ADR-895 S3.1：动态 Aurora 挂载可能落在 GPT 分区上，`part` 随挂载项返回
/// （静态 `/aurora` 整盘挂载为 `None`），ns 操作按同一区间发块 I/O。
#[cfg(feature = "aurorafs-rw")]
pub fn aurora_sub_of_vfs_path(path: &[u8]) -> Result<(u8, Option<Partition>, [u8; 256], usize), crate::filesystem::aurorafs::NsError> {
    use crate::filesystem::aurorafs::NsError;
    if path.is_empty() || path[0] != b'/' {
        return Err(NsError::BadPath);
    }
    let mut best: Option<(u8, usize, Option<Partition>)> = None;
    for m in MOUNTS.iter() {
        if m.backend != MountBackend::Aurora {
            continue;
        }
        let pref = m.prefix.as_bytes();
        let hit = if path == pref {
            Some(pref.len())
        } else if path.len() > pref.len() && &path[..pref.len()] == pref && path[pref.len()] == b'/' {
            Some(pref.len())
        } else {
            None
        };
        if let Some(plen) = hit {
            if best.map_or(true, |(_, l, _)| plen > l) {
                best = Some((m.port, plen, None));
            }
        }
    }
    // ADR-892：动态 Aurora 挂载同样参与 *at 路径映射（最长前缀）。
    #[cfg(feature = "mount")]
    {
        let mut g = DYN.lock();
        for d in g.get().iter() {
            if !d.used || d.backend != MountBackend::Aurora {
                continue;
            }
            let plen = d.plen as usize;
            let pref = &d.prefix[..plen];
            let hit = if path == pref {
                Some(plen)
            } else if path.len() > plen && &path[..plen] == pref && path[plen] == b'/' {
                Some(plen)
            } else {
                None
            };
            if let Some(plen) = hit {
                if best.map_or(true, |(_, l, _)| plen > l) {
                    best = Some((d.port, plen, d.part));
                }
            }
        }
    }
    let Some((port, plen, part)) = best else { return Err(NsError::Unsupported) };
    let sub: &[u8] = if path.len() == plen { b"/" } else { &path[plen..] };
    if sub.len() > host_aurorafs::namespace::PATH_CAPACITY {
        return Err(NsError::TooLong);
    }
    let mut out = [0u8; 256];
    out[..sub.len()].copy_from_slice(sub);
    Ok((port, part, out, sub.len()))
}

/// 命名空间 `*at` 后端统一执行入口（`op_code`：1=mkdir, 2=rename, 3=unlink, 4=truncate）。
/// 两个路径参数均先验证落在**同一个 Aurora 挂载**上；跨后端或跨挂载 rename 返回 `CrossDevice`。
#[cfg(feature = "aurorafs-rw")]
pub fn aurora_ns_vfs_op(
    op_code: u8,
    path1: &[u8],
    path2: &[u8],
    num: u64,
) -> Result<u64, crate::filesystem::aurorafs::NsError> {
    use crate::filesystem::aurorafs::{self, NsError};
    let Ok(s1) = core::str::from_utf8(path1) else { return Err(NsError::BadPath) };
    let (port1, part1, sub1, l1) = aurora_sub_of_vfs_path(path1)?;
    let sub1_str = core::str::from_utf8(&sub1[..l1]).map_err(|_| NsError::BadPath)?;

    let mut sub2_hold = [0u8; 256];
    let op = match op_code {
        1 => aurorafs::NsOp::Mkdir(sub1_str),
        2 => {
            let (port2, part2, sub2, l2) = aurora_sub_of_vfs_path(path2).map_err(|e| {
                if e == NsError::Unsupported { NsError::CrossDevice } else { e }
            })?;
            // 同一挂载 ⇔ 同一 (port, part)；区间不同就是另一块卷，rename 跨设备拒。
            if port2 != port1 || part2 != part1 {
                return Err(NsError::CrossDevice);
            }
            sub2_hold[..l2].copy_from_slice(&sub2[..l2]);
            let sub2_str = core::str::from_utf8(&sub2_hold[..l2]).map_err(|_| NsError::BadPath)?;
            aurorafs::NsOp::Rename(sub1_str, sub2_str)
        }
        3 => aurorafs::NsOp::Unlink(sub1_str),
        4 => aurorafs::NsOp::Truncate(sub1_str, num),
        _ => return Err(NsError::BadPath),
    };
    let _ = s1;

    // ADR-895 S3.1：分区挂载的 ns 操作在分区内 LBA 发块 I/O（整盘挂载 part=None 不变）。
    let res = with_block(port1, part1, |b| super::aurorafs_writebuf::with_txn_lock(|_| aurorafs::ns_apply(b, op)));
    match res {
        Ok(v) => {
            // 命名空间变更成功落盘后清除该路径旧脏缓存（防已删/改名/截断的文件被旧脏缓存复活）
            match op_code {
                1 | 3 | 4 => super::aurorafs_writebuf::drop_entry(port1, sub1_str.as_bytes()),
                2 => {
                    super::aurorafs_writebuf::drop_entry(port1, &sub1[..l1]);
                    if let Ok((_p2, _pt2, sp2, l2)) = aurora_sub_of_vfs_path(path2) {
                        super::aurorafs_writebuf::drop_entry(port1, &sp2[..l2]);
                    }
                }
                _ => {}
            }
            Ok(v)
        }
        Err(e) => Err(e),
    }
}

/// ADR-885：供 98 号 fsync 调用的共享缓存落盘入口（`aurorafs-rw` 档实装）。
#[cfg(feature = "aurorafs-rw")]
pub fn fsync_aurora_path(port: u8, path: &[u8]) -> bool {
    let r: Result<bool, ()> = with_block(port, root_block_part_for(port), |b| Ok(crate::filesystem::aurorafs::fsync_cached_file_on(b, port, path)));
    match r { Ok(ok) => ok, Err(_) => false }
}

/// ADR-895 S3.2：按挂载对象携带的分区区间提交（GPT 分区挂载的 `/PROJECT` 等）。
#[cfg(feature = "aurorafs-rw")]
pub fn fsync_aurora_path_on(port: u8, part: Option<crate::filesystem::vfs::Partition>, path: &[u8]) -> bool {
    let r: Result<bool, ()> = with_block(port, part, |b| Ok(crate::filesystem::aurorafs::fsync_cached_file_on(b, port, path)));
    match r { Ok(ok) => ok, Err(_) => false }
}

pub fn with_root_block<R>(f: impl FnOnce(&dyn Block) -> Result<R, VfsError>) -> Result<R, VfsError> {
    with_block(port(), root_part(), f)
}

fn with_block<T, E>(port: u8, part: Option<Partition>, f: impl FnOnce(&dyn Block) -> Result<T, E>) -> Result<T, E> {
    let disk = AhciDisk { port };
    match part {
        None => f(&disk),
        Some(pt) => {
            let pv = PartitionView { inner: &disk, part: pt };
            f(&pv)
        }
    }
}

fn open_on(port: u8, part: Option<Partition>, path: &str, flags: u64) -> Result<Opened, VfsError> {
    with_block(port, part, |b| {
        let fs = ReadOnlyFs::mount_cached(b)?;
        let stat = fs.lookup(path)?;
        if stat.is_dir() {
            // 写意图打在目录上没有意义（创建/截断是另一刀）。
            if flags == OPEN_WRITE {
                return Err(VfsError::BadFlags);
            }
            let state = DirState::new(&fs.bpb(), &stat)?;
            Ok(Opened::Dir { port, part, state, stat })
        } else {
            let cursor = fs.open(&stat)?;
            Ok(Opened::File { port, part, cursor, stat })
        }
    })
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
    let port = m.port;
    let part = m.part;
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    if m.backend == MountBackend::Aurora {
        // ADR-895 S3.1：Aurora 根可能是 GPT 分区视图（root=PARTUUID）；块视图与 `part`
        // 一起进入打开结果，后续读/写/seek/exec 全按同一区间走，绝不回退整盘。
        return with_block(port, part, |b| match crate::filesystem::aurorafs::open(b, port, sub) {
            Ok(crate::filesystem::aurorafs::AuroraOpened::File { cursor, stat }) =>
                Ok(Opened::AuroraFile { port, part, cursor, stat }),
            Ok(crate::filesystem::aurorafs::AuroraOpened::Dir { state, stat }) =>
                Ok(Opened::AuroraDir { port, part, state, stat }),
            Err(error) => Err(error),
        });
    }
    #[cfg(feature = "proc-dev")]
    if m.backend == MountBackend::Synthetic {
        let (ns, sb, len) = synth_parts(&m.prefix[..m.prefix_len], sub)?;
        return Ok(Opened::Synth { ns, sub: sb, len });
    }
    open_on(port, part, sub, flags)
}

/// ADR-890：合成挂载的打开结果——只携带路径，节点解析在 capability/sched 层。
/// 有效节点名全 ≤10 字节；子路径超 32 必不存在，直接 NotFound（不静默截断）。
#[cfg(feature = "proc-dev")]
fn synth_parts(prefix: &[u8], sub: &str) -> Result<(u8, [u8; 32], u8), VfsError> {
    // ns 两份声明：字面量 0/1 对应 proc_dev::NS_PROC/NS_DEV（storage 不引用内容层）。
    let ns = if prefix == b"/proc" { 0u8 } else { 1u8 };
    if sub.len() > 32 {
        return Err(VfsError::NotFound);
    }
    let mut sb = [0u8; 32];
    sb[..sub.len()].copy_from_slice(sub.as_bytes());
    Ok((ns, sb, sub.len() as u8))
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
    let port = m.port;
    let part = m.part;
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    if m.backend == MountBackend::Aurora {
        // **ADR-885：写打开不再写 1 字节占位**。盘上不存在时返回待创建句柄（`inode_lba=0`/`data_lba=0`），
        // 首次 `write` 才把数据写入 `(port, sub)` 共享写缓存；`fsync` 才真正落盘建 inode。
        // ADR-895 S3.1：分区根的块视图与 `part` 一起进结果（读/写/exec 同一区间）。
        let opened = with_block(port, part, |b| crate::filesystem::aurorafs::open(b, port, sub));
        return match opened {
            Ok(crate::filesystem::aurorafs::AuroraOpened::File { cursor, stat }) =>
                Ok(OpenedNode::AuroraFile { port, part, cursor, stat, mgen: m.mgen }),
            Ok(crate::filesystem::aurorafs::AuroraOpened::Dir { state, stat }) =>
                Ok(OpenedNode::AuroraDir { port, part, state, stat, mgen: m.mgen }),
            Err(crate::filesystem::vfs_ro::VfsError::NotFound) => {
                #[cfg(feature = "aurorafs-rw")]
                if flags == OPEN_WRITE || super::aurorafs_writebuf::has_entry(port, sub.as_bytes()) {
                    let plen = sub.len();
                    if plen == 0 || plen > crate::filesystem::aurorafs::WRITE_BUFFER_PATH_BYTES {
                        return Err(NodeError::Vfs(crate::filesystem::vfs_ro::VfsError::BadName));
                    }
                    let mut st_path = [0u8; host_aurorafs::namespace::PATH_FIELD_BYTES];
                    st_path[..plen].copy_from_slice(sub.as_bytes());
                    let stat = crate::filesystem::aurorafs::AuroraEntry {
                        path: st_path,
                        path_len: plen as u16,
                        size: 0,
                        is_dir: false,
                        inode_lba: 0,
                        mode: 0,
                    };
                    let cursor = crate::filesystem::aurorafs::AuroraCursor {
                        port: m.port,
                        root_lba: 0,
                        generation: 0,
                        data_lba: 0,
                        size: 0,
                        position: 0,
                        verifier: host_aurorafs::data::PayloadVerifier::new(host_aurorafs::data::DataHeader {
                            version: 0,
                            generation: 0,
                            payload_bytes: 0,
                            payload_sectors: 0,
                            payload_crc32c: 0,
                            replica_lba: 0,
                        }),
                        revision: 0,
                    };
                    return Ok(OpenedNode::AuroraFile { port, part, cursor, stat, mgen: m.mgen });
                }
                crate::log_info!("fs-open: aurora 打开失败 sub={} 不存在", sub);
                Err(NodeError::Vfs(crate::filesystem::vfs_ro::VfsError::NotFound))
            }
            Err(error) => {
                crate::log_info!("fs-open: aurora 打开失败 sub={} err={:?}", sub, error);
                Err(NodeError::Vfs(error))
            }
        };
    }
    #[cfg(feature = "proc-dev")]
    if m.backend == MountBackend::Synthetic {
        let (ns, sb, len) = synth_parts(&m.prefix[..m.prefix_len], sub).map_err(NodeError::Vfs)?;
        return Ok(OpenedNode::Synth { ns, sub: sb, len });
    }
    with_block(port, part, |b| {
        let fs = ReadOnlyFs::mount_cached(b).map_err(NodeError::Vfs)?;
        let (node, stat) = vfs_ro::open_node_entry(b, &fs.bpb(), sub, !m.writable)?;
        if stat.is_dir() {
            if flags == OPEN_WRITE {
                close_node_checked(&node);
                return Err(NodeError::Vfs(VfsError::BadFlags));
            }
            match DirState::new(&fs.bpb(), &stat) {
                Ok(state) => Ok(OpenedNode::Dir { port, part, state, stat, node, mgen: m.mgen }),
                Err(e) => {
                    close_node_checked(&node);
                    Err(NodeError::Vfs(e))
                }
            }
        } else {
            match fs.open(&stat) {
                Ok(cursor) => Ok(OpenedNode::File { port, part, cursor, stat, node, mgen: m.mgen }),
                Err(e) => {
                    close_node_checked(&node);
                    Err(NodeError::Vfs(e))
                }
            }
        }
    })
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
    // ADR-900：StatV1 尾部保留 4 字节（原恒 0）在有 Aurora 后端标志时承载 inode mode。
    put_u32(&mut record, 44, entry.mode);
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

/// `root=` 解析或绑定失败的原因（点名输出，不合并成笼统“挂载失败”）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootFailReason {
    BadArgument,
    NotFound,
    Ambiguous,
    BadPartition,
    NotFat32,
    NotAuroraFs,
}

/// 启动 `root=` 选根结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootApply {
    /// 命令行未给 `root=`，保持既有根行为不变。
    Default,
    /// 成功绑定指定卷根。
    Applied { port: u8, part: Option<Partition>, vol_bytes: u64 },
    /// 显式 `root=` 失败并已失败关闭（根指向不可读空区间，绝不回退默认口卷）。
    Failed(RootFailReason),
}

/// 显式 `root=` 失败关闭：把 `/` 的 `root_part` 设为 `last < base` 空区间。
/// `Partition::sectors()` 对该区间返回 0，`PartitionView` 在发起任何底层块 I/O 之前
/// 就返回 `BeyondPartition`，从结构上保证不会回退读到口 5 的整盘卷。
pub fn fail_closed_root(reason: RootFailReason) -> RootApply {
    set_root_part(Some(Partition { base: 1, last: 0 }));
    crate::log_warn!("root-resolve: FAILED reason={:?} fail-closed（拒绝回退默认口号卷）", reason);
    RootApply::Failed(reason)
}

/// 在给定块视图（整盘或分区）上挂载并执行闭包，供 exec 校验等外部调用方复用。
/// 与 `open_on` 同一 `part` 分支语义，避免调用方各自重复拼装 `PartitionView`（守 ADR-044 棘轮）。
pub fn with_mounted_fs<R>(
    port: u8,
    part: Option<Partition>,
    cursor: vfs_ro::ReadCursor,
    f: impl FnOnce(&vfs_ro::ReadOnlyFs<'_>, vfs_ro::ReadCursor) -> R,
) -> Result<R, VfsError> {
    with_block(port, part, |b| {
        let fs = ReadOnlyFs::mount(b)?;
        Ok(f(&fs, cursor))
    })
}

/// 判断给定块视图是不是 FAT 卷且 BPB 偏移 67 的 `BPB_VolID` 等于 `want`（含 BootSig 检查）。
/// 返回该卷总字节数。不改 `Bpb` 结构体布局。
fn fat_volid_match(d: &dyn Block, want: u32) -> Option<u64> {
    let Ok(fs) = ReadOnlyFs::mount(d) else { return None };
    let total_bytes = fs.bpb().total_sectors.saturating_mul(512);
    let mut sec = [0u8; 512];
    if d.read_sectors(0, &mut sec).is_err() {
        return None;
    }
    if sec[66] != 0x28 && sec[66] != 0x29 {
        return None;
    }
    let got = u32::from_le_bytes([sec[67], sec[68], sec[69], sec[70]]);
    if got == want { Some(total_bytes) } else { None }
}

/// ADR-892：纯卷扫描（**无副作用**）：`RootSelector` → (port, part, vol_bytes)。
/// mount(110) 与 `apply_root_selector` 共用这一份扫描——前者绝不动全局根。
fn scan_volume(sel: &RootSelector, online_ports: &[u8]) -> Result<(u8, Option<Partition>, u64), RootFailReason> {
    match sel {
        RootSelector::Default => Err(RootFailReason::NotFound),
        RootSelector::PartUuid(target) => {
            let mut total_hits = 0usize;
            let mut hit: Option<(u8, u64, u64, u64, u64)> = None;
            for &port in online_ports {
                if port >= 32 {
                    continue;
                }
                let disk = AhciDisk { port };
                let mut local_n = 0usize;
                let mut local_first = (0u64, 0u64);
                let scanned = crate::filesystem::gpt::scan(&disk, &mut |e| {
                    if !e.is_empty() && e.unique_guid == *target {
                        local_n += 1;
                        if local_n == 1 {
                            local_first = (e.first_lba, e.last_lba);
                        }
                    }
                });
                if let Ok(tbl) = scanned {
                    if local_n > 0 {
                        total_hits += local_n;
                        if hit.is_none() {
                            hit = Some((port, local_first.0, local_first.1, tbl.header.first_usable, tbl.header.last_usable));
                        }
                    }
                }
            }
            crate::log_info!("root-resolve: PARTUUID scan ports={} hits={}", online_ports.len(), total_hits);
            if total_hits == 0 {
                return Err(RootFailReason::NotFound);
            }
            if total_hits > 1 {
                return Err(RootFailReason::Ambiguous);
            }
            let Some((hp, first_lba, last_lba, first_usable, last_usable)) = hit else {
                return Err(RootFailReason::NotFound);
            };
            let part = Partition { base: first_lba, last: last_lba };
            if first_lba < first_usable || last_lba > last_usable || last_lba < first_lba {
                return Err(RootFailReason::BadPartition);
            }
            let disk = AhciDisk { port: hp };
            let pv = PartitionView { inner: &disk, part };
            match ReadOnlyFs::mount(&pv) {
                Ok(fs) => {
                    let vol_bytes = fs.bpb().total_sectors.saturating_mul(512);
                    let hexs = crate::filesystem::root_arg::format_partuuid(target);
                    let hex_str = core::str::from_utf8(&hexs).unwrap_or("?");
                    crate::log_info!("root-resolve: ok kind=PARTUUID port={} base={} last={} partuuid={} vol_bytes={}",
                        hp, part.base, part.last, hex_str, vol_bytes);
                    Ok((hp, Some(part), vol_bytes))
                }
                Err(_) => {
                    // ADR-895 S3.1：GPT 分区 AuroraFS 根解禁——FAT 探测不中时按 AuroraFS
                    // 再探（与 Linux 同语义：`root=` 只负责定位分区，后端由 `rootfstype=`
                    // 决定；只给 `root=` 不给 `rootfstype=aurorafs` 时 FAT 根挂载会可见地失败，
                    // 绝不静默回退）。`vol_bytes` 记分区区间字节数（AuroraFS 卷没有 BPB 总扇区）。
                    // 仅 `aurorafs-rw` 档可写根后端存在；其余档维持 NotFat32 失败关闭。
                    #[cfg(feature = "aurorafs-rw")]
                    if crate::filesystem::aurorafs::probe_aurorafs_volume(&pv) {
                        let vol_bytes = part.sectors().saturating_mul(512);
                        let hexs = crate::filesystem::root_arg::format_partuuid(target);
                        let hex_str = core::str::from_utf8(&hexs).unwrap_or("?");
                        crate::log_info!("root-resolve: ok kind=PARTUUID aurorafs port={} base={} last={} partuuid={} vol_bytes={}",
                            hp, part.base, part.last, hex_str, vol_bytes);
                        return Ok((hp, Some(part), vol_bytes));
                    }
                    Err(RootFailReason::NotFat32)
                }
            }
        }
        RootSelector::FatVolId(want) => {
            // 每块盘最多展开前 8 个非空 GPT 分区项做 FAT 探测（栈上 8×16=128 字节，常量名不以 MAX_ 开头）。
            const PART_SCAN_CAP: usize = 8;
            let mut hits = 0usize;
            let mut first_hit: Option<(u8, Option<Partition>, u64)> = None;
            for &port in online_ports {
                if port >= 32 {
                    continue;
                }
                let disk = AhciDisk { port };
                if let Some(vb) = fat_volid_match(&disk, *want) {
                    hits += 1;
                    if first_hit.is_none() {
                        first_hit = Some((port, None, vb));
                    }
                }
                let mut ranges = [(0u64, 0u64); PART_SCAN_CAP];
                let mut rn = 0usize;
                let scanned = crate::filesystem::gpt::scan(&disk, &mut |e| {
                    if !e.is_empty() && e.last_lba >= e.first_lba && rn < PART_SCAN_CAP {
                        ranges[rn] = (e.first_lba, e.last_lba);
                        rn += 1;
                    }
                });
                if scanned.is_err() {
                    continue;
                }
                for &(b_lba, l_lba) in ranges.iter().take(rn) {
                    let part = Partition { base: b_lba, last: l_lba };
                    let pv = PartitionView { inner: &disk, part };
                    if let Some(vb) = fat_volid_match(&pv, *want) {
                        hits += 1;
                        if first_hit.is_none() {
                            first_hit = Some((port, Some(part), vb));
                        }
                    }
                }
            }
            if hits == 0 {
                return Err(RootFailReason::NotFound);
            }
            if hits > 1 {
                return Err(RootFailReason::Ambiguous);
            }
            let Some((hp, part_opt, vb)) = first_hit else {
                return Err(RootFailReason::NotFound);
            };
            crate::log_info!("root-resolve: ok kind=FATUUID port={} has_part={} base={} vol_bytes={}",
                hp, part_opt.is_some(), part_opt.map_or(0, |p| p.base), vb);
            Ok((hp, part_opt, vb))
        }
    }
}

/// 按已解析的 `RootSelector` 绑定 `/` 根（必须在任何 VFS 句柄创建之前调用）。
pub fn apply_root_selector(sel: RootSelector, online_ports: &[u8]) -> RootApply {
    if matches!(sel, RootSelector::Default) {
        return RootApply::Default;
    }
    match scan_volume(&sel, online_ports) {
        Ok((hp, part_opt, vb)) => {
            set_port(hp);
            set_root_part(part_opt);
            RootApply::Applied { port: hp, part: part_opt, vol_bytes: vb }
        }
        Err(reason) => fail_closed_root(reason),
    }
}

/// 命令行入口（由 `main.rs` 在 boot 早期句柄创建前调用一次）。
pub fn boot_root_cmdline(cmdline: Option<&[u8]>, online_ports: &[u8]) -> RootApply {
    let bytes = cmdline.unwrap_or(&[]);
    match crate::filesystem::root_arg::parse(bytes) {
        Ok(sel) => apply_root_selector(sel, online_ports),
        Err(err) => {
            crate::log_warn!("root-resolve: 参数解析失败 err={:?}", err);
            fail_closed_root(RootFailReason::BadArgument)
        }
    }
}

// ===================== ADR-884：可写卷 `w=` 统一目标与绑定 =====================

// ADR-884：可写卷 `/w` 运行期目标（放在 `fs_open` 因 `fs-rw` 蕴含 `fs-open`，避免无 `fs-rw` 档反向依赖 `fs_rw` 模块）。
static W_PORT: AtomicU8 = AtomicU8::new(0);
static W_PART_BASE: AtomicU64 = AtomicU64::new(0);
static W_PART_LAST: AtomicU64 = AtomicU64::new(0);
static W_HAS_PART: AtomicU8 = AtomicU8::new(0);

/// 当前可写卷目标口号（默认 4，与 `fs_rw::PORT` 同数）。
pub fn w_port() -> u8 {
    let p = W_PORT.load(Ordering::Relaxed);
    if p == 0 { 4 } else { p }
}

/// 当前可写卷目标分区区间（`None` 表示整盘）。
pub fn w_part() -> Option<Partition> {
    if W_HAS_PART.load(Ordering::Acquire) == 0 {
        return None;
    }
    Some(Partition {
        base: W_PART_BASE.load(Ordering::Relaxed),
        last: W_PART_LAST.load(Ordering::Relaxed),
    })
}

/// 设置可写卷运行期目标（boot 期单写者；用例测后恢复）。
pub fn set_w_target(port: u8, part: Option<Partition>) {
    W_PORT.store(port, Ordering::Relaxed);
    match part {
        None => W_HAS_PART.store(0, Ordering::Release),
        Some(pt) => {
            W_PART_BASE.store(pt.base, Ordering::Relaxed);
            W_PART_LAST.store(pt.last, Ordering::Relaxed);
            W_HAS_PART.store(1, Ordering::Release);
        }
    }
}


/// 纯函数：裸状态窗口 `[window_start, window_start + window_sectors)` 是否落在 GPT 未分配可用空隙内。
/// `last_usable` 由 GPT 头保证小于备份 GPT 头 LBA，因此满足本函数即同时在物理容量内且避开备份 GPT。
pub fn state_window_free(
    first_usable: u64,
    last_usable: u64,
    window_start: u64,
    window_sectors: u64,
    overlaps_partition: bool,
) -> bool {
    if window_sectors == 0 || overlaps_partition {
        return false;
    }
    let Some(end_excl) = window_start.checked_add(window_sectors) else { return false };
    window_start >= first_usable && end_excl - 1 <= last_usable
}

/// 在给定在线口列表中找状态区宿主：必须是含 ESP 类型分区且状态窗口位于未分配空隙的 GPT 盘。
pub fn find_state_host_port(online_ports: &[u8], window_start: u64, window_sectors: u64) -> Option<u8> {
    let end_excl = window_start.checked_add(window_sectors)?;
    if window_sectors == 0 {
        return None;
    }
    for &port in online_ports {
        if port >= 32 {
            continue;
        }
        let disk = AhciDisk { port };
        let mut has_esp = false;
        let mut overlaps = false;
        let scanned = crate::filesystem::gpt::scan(&disk, &mut |e| {
            if e.is_empty() {
                return;
            }
            if e.type_guid == crate::filesystem::gpt::ESP_TYPE_GUID {
                has_esp = true;
            }
            if crate::filesystem::root_arg::ranges_overlap(e.first_lba, e.last_lba, window_start, end_excl - 1) {
                overlaps = true;
            }
        });
        if let Ok(tbl) = scanned {
            if has_esp && state_window_free(tbl.header.first_usable, tbl.header.last_usable, window_start, window_sectors, overlaps) {
                return Some(port);
            }
        }
    }
    None
}

/// 纯函数：`w` 候选视图是否与当前 `/` 根视图在同一块盘上区间重叠（防止 `/w` 绕过只读根边界）。
pub fn w_overlaps_root(root_port: u8, root_part: Option<Partition>, w_port: u8, w_part: Option<Partition>) -> bool {
    if root_port != w_port {
        return false;
    }
    let (rb, rl) = root_part.map_or((0u64, u64::MAX), |p| (p.base, p.last));
    let (wb, wl) = w_part.map_or((0u64, u64::MAX), |p| (p.base, p.last));
    crate::filesystem::root_arg::ranges_overlap(rb, rl, wb, wl)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WFailReason {
    BadArgument,
    NotFound,
    Ambiguous,
    OverlapRoot,
    NotFat32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WApply {
    Default,
    Applied { port: u8, part: Option<Partition>, vol_bytes: u64 },
    Failed(WFailReason),
}

/// 显式 `w=` 失败关闭：把 `w` 视图设为 `last < base` 空区间，绝不回退写口 4 默认可写卷。
pub fn fail_closed_w(reason: WFailReason) -> WApply {
    let p = self::w_port();
    set_w_target(p, Some(Partition { base: 1, last: 0 }));
    crate::log_warn!("w-resolve: FAILED reason={:?} fail-closed（/w 拒绝回退默认口卷）", reason);
    WApply::Failed(reason)
}

fn finish_w_candidate(hits: usize, hit: Option<(u8, Option<Partition>)>, kind: &str) -> WApply {
    if hits == 0 {
        return fail_closed_w(WFailReason::NotFound);
    }
    if hits > 1 {
        return fail_closed_w(WFailReason::Ambiguous);
    }
    let Some((hp, part_opt)) = hit else {
        return fail_closed_w(WFailReason::NotFound);
    };
    if w_overlaps_root(self::port(), self::root_part(), hp, part_opt) {
        crate::log_warn!("w-resolve: 与 / 根区间重叠 port={}，拒绝可写挂载", hp);
        return fail_closed_w(WFailReason::OverlapRoot);
    }
    let mounted = with_block(hp, part_opt, |b| {
        ReadOnlyFs::mount(b).map(|fs| fs.bpb().total_sectors.saturating_mul(512))
    });
    match mounted {
        Ok(vol_bytes) => {
            set_w_target(hp, part_opt);
            crate::log_info!(
                "w-resolve: ok kind={} port={} has_part={} base={} vol_bytes={}",
                kind, hp, part_opt.is_some(), part_opt.map_or(0, |p| p.base), vol_bytes
            );
            WApply::Applied { port: hp, part: part_opt, vol_bytes }
        }
        Err(_) => fail_closed_w(WFailReason::NotFat32),
    }
}

/// 按已解析 `w=` 选择器绑定可写卷（在 `root=` 应用之后、句柄创建之前调用）。
pub fn apply_w_selector(sel: RootSelector, online_ports: &[u8]) -> WApply {
    match sel {
        RootSelector::Default => {
            set_w_target(4, None);
            WApply::Default
        }
        RootSelector::PartUuid(target) => {
            let mut total_hits = 0usize;
            let mut hit: Option<(u8, Option<Partition>)> = None;
            for &port in online_ports {
                if port >= 32 {
                    continue;
                }
                let disk = AhciDisk { port };
                let mut local_n = 0usize;
                let mut local_range = (0u64, 0u64);
                if crate::filesystem::gpt::scan(&disk, &mut |e| {
                    if !e.is_empty() && e.unique_guid == target {
                        local_n += 1;
                        if local_n == 1 {
                            local_range = (e.first_lba, e.last_lba);
                        }
                    }
                }).is_err() {
                    continue;
                }
                if local_n > 0 {
                    total_hits += local_n;
                    if hit.is_none() {
                        hit = Some((port, Some(Partition { base: local_range.0, last: local_range.1 })));
                    }
                }
            }
            finish_w_candidate(total_hits, hit, "PARTUUID")
        }
        RootSelector::FatVolId(want) => {
            const PART_SCAN_CAP: usize = 8;
            let mut hits = 0usize;
            let mut first_hit: Option<(u8, Option<Partition>)> = None;
            for &port in online_ports {
                if port >= 32 {
                    continue;
                }
                let disk = AhciDisk { port };
                if fat_volid_match(&disk, want).is_some() {
                    hits += 1;
                    if first_hit.is_none() {
                        first_hit = Some((port, None));
                    }
                }
                let mut ranges = [(0u64, 0u64); PART_SCAN_CAP];
                let mut rn = 0usize;
                let scanned = crate::filesystem::gpt::scan(&disk, &mut |e| {
                    if !e.is_empty() && e.last_lba >= e.first_lba && rn < PART_SCAN_CAP {
                        ranges[rn] = (e.first_lba, e.last_lba);
                        rn += 1;
                    }
                });
                if scanned.is_err() {
                    continue;
                }
                for &(b_lba, l_lba) in ranges.iter().take(rn) {
                    let part = Partition { base: b_lba, last: l_lba };
                    let pv = PartitionView { inner: &disk, part };
                    if fat_volid_match(&pv, want).is_some() {
                        hits += 1;
                        if first_hit.is_none() {
                            first_hit = Some((port, Some(part)));
                        }
                    }
                }
            }
            finish_w_candidate(hits, first_hit, "FATUUID")
        }
    }
}

/// 命令行入口：解析并应用 `w=`（未给 `w=` 时显式复位默认口 4 整盘）。
pub fn boot_w_cmdline(cmdline: Option<&[u8]>, online_ports: &[u8]) -> WApply {
    let bytes = cmdline.unwrap_or(&[]);
    match crate::filesystem::root_arg::parse_w(bytes) {
        Ok(sel) => apply_w_selector(sel, online_ports),
        Err(err) => {
            crate::log_warn!("w-resolve: 参数解析失败 err={:?}", err);
            fail_closed_w(WFailReason::BadArgument)
        }
    }
}

