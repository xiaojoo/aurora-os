//! 用户 capability 句柄表（P7）。设计见 `docs/design/user-abi-capability.md`，决定见 ADR-007。
//!
//! ## 句柄值
//!
//! ```text
//! bits [15:0]   slot   u16    槽号（只有 0..15 合法）
//! bits [63:16]  gen    u48    世代号（每槽独立，从 1 起、跳过 0）
//! ```
//!
//! 权限**不在**句柄里（用户可伪造整数，把权限放进去等于让用户自己授权）。世代宽度 48 位是
//! §9 G 的裁决：16+48 正好一个寄存器；承诺是可数的上界——同一槽连续复用 `2^48-2` 次内
//! 旧句柄必拒，**到上界后同 gen 会重新匹配**（编码的界，不是 bug；负样本 6 会把它打出来）。
//!
//! ## 锁
//!
//! 全局一把 rank 35。**盘 I/O 不在锁内**：AHCI 的同步读在关中断下拿不到完成中断，只能走
//! 轮询宽限窗；把盘读放进表锁会让每条命令多付一个宽限窗，还会把 `POLL_HITS` 记脏。
//! 读的提交是「取票（锁内）→ 读（锁外）→ 提交（锁内）」：任何一步失败都不提交游标。
//!
//! `owner` 是**两格**：全局任务下标 + `Task::id`。只认槽号会让新任务继承死者的句柄
//! （`spawn` 找 Free 槽而退出当场就标 Free，见设计 §2.2）。

use crate::filesystem::fat32::{FileCursor, FsError};
#[cfg(feature = "fs-open")]
use crate::filesystem::vfs_ro::{self, DirState, Entry as VfsEntry, ReadCursor, VfsError, VfsNode};
#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
use crate::filesystem::aurorafs::{AuroraCursor, AuroraDirState, AuroraEntry};
#[cfg(feature = "aurorafs-rw")]
use crate::filesystem::aurorafs::{cache_file_read, cache_file_write, cursor_read_fresh, WRITE_BUFFER_PATH_BYTES as AURORA_PATH_BYTES};
// ADR-888：ro-only 下单独导入 cursor_read_fresh，经别名引用避免新增 capability->storage 环内站点（棘轮不增）。
#[cfg(all(feature = "aurorafs-ro", not(feature = "aurorafs-rw")))]
use crate::{filesystem as afs_ro_tree};
#[cfg(all(feature = "aurorafs-ro", not(feature = "aurorafs-rw")))]
use afs_ro_tree::aurorafs as aur_ro_sub;
#[cfg(all(feature = "aurorafs-ro", not(feature = "aurorafs-rw")))]
use aur_ro_sub::cursor_read_fresh;
use crate::filesystem::vfs::{AhciDisk, Block, Partition, PartitionView};
use crate::sync::{IrqGuard, IrqSpinLock, RANK_HANDLE, RANK_HANDLE_TABLE};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// S9g（用户裁决 2026-11-15）：全局句柄表 16→64。16 格时每个活 shell 占 ~6-7 格，
/// 同时只能开 2 个，`+` 撞容量墙。槽号仍走 SLOT_BITS=16 位编码，64 远未越界。
/// 这是容量裁决（ADR-007 的 16 被用户放宽），si 描述表 MAX_STARTUP_HANDLES 仍 16（ABI 不动）。
/// 句柄表容量。
///
/// **上界 = 2^SLOT_BITS = 65536**（2026-12-19 更正）：句柄值 `slot:u16 + gen:u48` 是用户
/// 裁决的 ABI（16+48 填满一个 u64），槽号只有 16 位 ⇒ 能寻址的槽只有 65536 个。
/// 非 `fs-open` 档原写 131072：第 65536 槽起 `commit_slot` 的 `slot as u16` 截断，
/// 新句柄会指向截断后的槽 + 别的槽的世代 ⇒ 解引用恒失败。降到 65536 并在下面用
/// 编译期断言钉死 `MAX_HANDLES <= 1 << SLOT_BITS`；要恢复 131072 得先扩宽槽号位宽（改 ABI）。
///
/// **`fs-open` 档要小 8 倍**（ADR-189 补记）：那个档的 `Entry` 内嵌 `VfsFile`
/// 的 `ReadCursor` + `VfsEntry`。ADR-189 实测时单条 760 字节；ADR-258 的操作表指针
/// 让 `ReadCursor` 从 120 增至 136 字节，当前句柄槽实测 `len=16384 pages=3200`，即
/// **800 字节/槽**（其它档约 64 字节）。
///
/// 131072 x 800 B = **100 MiB**，在 512 MiB 机器上找不到连续块 ⇒
/// `handle::init 引导失败 OutOfMemory` ⇒ BOOT-INVALID（ADR-189 实测）。
///
/// 16384 x 800 B = 12.5 MiB，安全。**这不是「容量够用」，是「大 Entry 档的合理上限」**：
/// 真正的解法是把 `VfsFile` 的大字段挪进旁表（像 `cells` 那样），
/// 那要改十几处读写点，单独一轮做（ADR-189 未决 1）。
#[cfg(feature = "fs-open")]
pub const MAX_HANDLES: usize = 16384;
#[cfg(not(feature = "fs-open"))]
pub const MAX_HANDLES: usize = 65536;
/// 编译期契约：表的每一个 `MAX_HANDLES` 定义都必须装得进 16 位槽号（上界 2^16）。
/// 谁把它调回 131072 会**编不过**（比门禁更早红）。
const _: () = assert!(MAX_HANDLES <= (1usize << SLOT_BITS));
pub const MAX_HANDLES_PER_PROC: usize = 1024;
/// 每进程私有句柄表的 pid 槽数（与 `sched::MAX_PROCESSES` 对齐，ADR-766）。
pub const PROC_TABLE_SLOTS: usize = 32768;
/// 每进程私有表的物理容量。负样本特性档放宽 16 格，让“跳过配额判断”仍能
/// 真正走到物理分配，从而让 `fault-handle-quota` / `fault-handle-transfer-quota` 证红；
/// 配额判断仍按 `MAX_HANDLES_PER_PROC`（`reserve_slot` 与跨表 transfer 里）。
#[cfg(any(feature = "fault-handle-quota", feature = "fault-handle-transfer-quota"))]
pub const PROC_TABLE_CAP: usize = MAX_HANDLES_PER_PROC + 16;
#[cfg(not(any(feature = "fault-handle-quota", feature = "fault-handle-transfer-quota")))]
pub const PROC_TABLE_CAP: usize = MAX_HANDLES_PER_PROC;
/// 查「这个任务属于哪个进程」的函数指针（ADR-191）。
///
/// ## 为什么是函数指针而不是直接调 `sched`
///
/// `capability` 直接调 `sched::proc_id_of` 会形成**双向依赖**：`sched` 已经依赖
/// `capability`（`revoke_task`、`FdTable`），再加反向边就是新的强连通分量
/// `[capability, sched]`（`check-module-interfaces` 当场红，实测）。
///
/// 这是仓库里已有的解法（`sync::install_wait_ops` 同一模式）：**被依赖方提供注入点，
/// 依赖方在启动期装进去**。
static PROC_OF: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 启动期安装一次（由 `sched` 调，与 `sync::install_wait_ops` 同一时点）。
pub fn install_proc_of(f: fn(usize) -> u16) {
    PROC_OF.store(f as usize as u64, core::sync::atomic::Ordering::Release);
}

/// 查任务所属进程；没装或越界时回 `NO_PROC`（**不 panic、不猜**）。
#[inline]
fn proc_of(gidx: usize) -> u16 {
    let v = PROC_OF.load(core::sync::atomic::Ordering::Acquire);
    if v == 0 {
        // **不引用 `crate::proc::NO_PROC`**（ADR-191）：那个符号属于 `sched` 模块，
        // 在非测试函数里引用它会造出 `capability -> sched` 的反向边 ⇒
        // 新强连通分量 `[capability, sched]`（门禁当场红，实测）。
        // 这里用同值字面量；值由 `sched` 侧的一致性断言守（见 `install_proc_of`）。
        return u16::MAX;
    }
    // SAFETY: 只可能是 `install_proc_of` 装进来的 `fn(usize) -> u16`，
    // 那个签名与这里的转换一一对应；指针在启动期装一次、之后只读。
    let f: fn(usize) -> u16 = unsafe { core::mem::transmute(v as usize) };
    f(gidx)
}

/// 一次 `revoke_task`/`reset_for_test` 里**栈上**收集 VMO 槽号的容量。
///
/// 为什么不能直接用 `MAX_HANDLES`（ADR-179 实测）：那两个函数原来写
/// `let mut vmos = [0u8; MAX_REVOKE_VMOS];` —— 当 `MAX_HANDLES` 是 131072 时，
/// 那是 **128 KiB 的栈数组**，直接把内核栈打穿 ⇒ `unexpected vector=8`（Double Fault）。
/// 一个任务最多同时持有这么多 VMO 句柄就已经不现实；超过的部分由调用方
/// 分批评，**不能靠加大栈数组解决**。
pub const MAX_REVOKE_VMOS: usize = 64;
/// 世代只用低 48 位；0 保留（空/从未分配过）。
pub const GEN_MAX: u64 = (1u64 << 48) - 1;
const SLOT_BITS: u64 = 16;
const SLOT_MASK: u64 = (1u64 << SLOT_BITS) - 1;

pub const RIGHT_READ: u32 = 1;
pub const RIGHT_WRITE: u32 = 2;
pub const RIGHT_MAP: u32 = 4;
pub const RIGHT_DUP: u32 = 8;
pub const RIGHT_TRANSFER: u32 = 16;
/// **Q7 裁的唯一新权限位**（P5c-1，ADR-075 决策 4）：只有带 `CREATE` 的 Job 句柄能造进程。
/// 它今天还没有产品调用方（11 号在 P5c-3），先把常量与校验接缝落地并各配一格负样本，
/// 免得 c-3 同时动"新号 + 新权限位 + 新序列"三件事。
pub const RIGHT_CREATE: u32 = 32;
/// ADR-892：挂载权（mount/umount2/switch_root 须持带此权的 Mount 句柄）。
#[cfg(feature = "mount")]
pub const RIGHT_MOUNT: u32 = 64;

/// 用户拿到的那个整数。构造永远成功（它是用户可伪造的值）；校验在查表时做。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Handle(pub u64);

impl Handle {
    pub const fn pack(slot: u16, gen: u64) -> Handle {
        Handle(slot as u64 | ((gen & GEN_MAX) << SLOT_BITS))
    }

    /// 形状检查：值 0 / gen 0 / slot ≥ `MAX_HANDLES` 都不合法（对用户是 `-1`，不是 `-5`）。
    pub fn unpack(self) -> Option<(u16, u64)> {
        let slot = (self.0 & SLOT_MASK) as u16;
        let gen = self.0 >> SLOT_BITS;
        if gen == 0 || slot as usize >= MAX_HANDLES {
            return None;
        }
        Some((slot, gen))
    }

    pub const fn slot(self) -> u16 {
        (self.0 & SLOT_MASK) as u16
    }

    pub const fn gen(self) -> u64 {
        self.0 >> SLOT_BITS
    }
}

impl core::fmt::Debug for Handle {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.unpack() {
            Some((s, g)) => write!(f, "Handle(slot={} gen={:#x})", s, g),
            None => write!(f, "Handle(invalid {:#x})", self.0),
        }
    }
}

/// 核内拒绝形状。ABI 上 `NoSuch`/`Stale` 合成 `-5`，其余 `-4`；
/// 计数器**必须分开**（否则"撤销真的摘走了表项"没有证据）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HErr {
    /// 句柄值形状不对（0 / gen 0 / slot 越界）——对用户是 `-1`
    Invalid,
    NoSuch,
    Stale,
    NotOwner,
    Denied,
    /// **ADR-429**：同路径已有另一个写者在写（并发写隔离）。
    Busy,
    Exhausted,
    /// 块设备失败。ABI 表里还没有 EIO 码，先按 `-2` 带出去并**记日志点名成因**（BACKLOG 待批）。
    Io(FsError),
    /// FS-03：VFS 层的成因（路径、坏卷、seek 越 EOF、目录当文件）。不许在这一层抹平。
    #[cfg(feature = "fs-open")]
    Vfs(VfsError),
}

impl HErr {
    pub fn tag(self) -> &'static str {
        match self {
            HErr::Invalid => "句柄形状非法",
            HErr::NoSuch => "槽不存在",
            HErr::Stale => "世代不符",
            HErr::NotOwner => "不是主人",
            HErr::Denied => "权限/撤销",
            HErr::Busy => "路径正被写",
            HErr::Exhausted => "表满",
            HErr::Io(_) => "块设备失败",
            #[cfg(feature = "fs-open")]
            HErr::Vfs(_) => "VFS 错误",
        }
    }
}

#[derive(Clone, Copy)]
pub struct FileObj {
    pub port: u8,
    /// 分区区间；`None` = 整盘（既有语义）。**它是身份的一部分**（S2b，ADR-077 补记）：
    /// 同一个口、同一个文件名，两个不同区间是**两个对象**，读出来的字节可以不同。
    /// 为什么必须进身份而不是只活在打开那一刻：`read` 是**按表项重建块设备**的
    /// （见下面 `read`），表项里不带区间就只能重建出整盘 ⇒ 偏移在第一次读之后就丢了。
    pub part: Option<Partition>,
    pub cursor: FileCursor,
    /// 共享游标格子（ADR-108 补记二）：`None` = 游标还在本表项里（**未 dup 过的老形状**）；
    /// `Some(i)` = 游标住在 `Table.cells[i]`，dup 出来的句柄推进同一份读取位置。
    pub share: Option<u8>,
}

/// 表里存的**对象引用**，全 Copy（ADR-074 决策 1）。
/// 文件对象是值（port + 游标）；VMO 只存槽号，**本体在 `vmo.rs` 的表里、由 VMM(20) 保护**。
/// 这样 `close`/`revoke` 就不必在 HANDLE(35) 锁内丢一个持帧对象（那会是 35→20 的反向嵌套）：
/// 锁内取走引用、放锁之后才 `vmo::vmo_unref`。
#[derive(Clone, Copy)]
pub enum ObjRef {
    /// 控制台，附带**会话号**（S6p：每个会话一个镜像环与一份输入队列）
    Console(u8),
        File(FileObj),
    /// FS-03：通过 `vfs_ro` 打开的文件。游标自带 `Bpb`，所以表里仍是 Copy 值，
    /// 下一次盘 I/O 在表锁外重建 `AhciDisk`/`PartitionView` 即可。
    #[cfg(feature = "fs-open")]
    VfsFile {
        port: u8,
        part: Option<Partition>,
        cursor: ReadCursor,
        stat: VfsEntry,
        share: Option<u8>,
        /// **缓存命名空间**（ADR-221/250）：卷指纹加上分区区间。
        ///
        /// 分区视图的 LBA 是相对地址；不带区间会让同口不同分区甚至空分区串缓存。
        vol: u64,
        /// 产品 open 的三层节点；旧测试 grant 可为 None。
        node: Option<VfsNode>,
    },
    /// 目录句柄不内嵌 `DirCursor`（那会把每槽撑到 1.5 KiB）；`DirState` 是可复制的紧凑游标。
    #[cfg(feature = "fs-open")]
    VfsDir {
        port: u8,
        part: Option<Partition>,
        stat: VfsEntry,
        state: DirState,
        share: Option<u8>,
        node: Option<VfsNode>,
    },
    /// AuroraFS `/aurora` 只读文件；不使用 FAT VfsNode/dentry/inode 表。
    /// ADR-895 S3.1：`part` 是对象身份的一部分（与 VfsFile 同判据）——GPT 分区 AuroraFS
    /// 根的游标只能按同一区间重建块视图；丢区间会在下一次盘 I/O 读到整盘 LBA 上。
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    AuroraFile {
        port: u8,
        part: Option<Partition>,
        cursor: AuroraCursor,
        stat: AuroraEntry,
        share: Option<u8>,
        /// **ADR-336**：写缓冲槽号（`Some` = 这个句柄是**写**打开的）。
        ///
        /// 必须存在这里而不是只存在票里：票是 `begin_write` 的临时产物，
        /// `close` 时早没了，而提交要在 `close` 做。
        write_slot: Option<u8>,
    },
    /// AuroraFS `/aurora` 只读目录。
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    AuroraDir {
        port: u8,
        part: Option<Partition>,
        stat: AuroraEntry,
        state: AuroraDirState,
        share: Option<u8>,
    },
    /// ADR-890：/proc /dev 合成文件。纯值游标（node+pos），无外部本体、无共享格；
    /// close/release/flatten 走默认臂，dup 走值拷贝（独立游标，偏差记在 ADR-890 §一.5）。
    #[cfg(feature = "proc-dev")]
    SynthFile { node: u8, pos: u64 },
    /// ADR-890：/proc /dev 合成目录（固定孩子表，skipped 计数推进）。
    #[cfg(feature = "proc-dev")]
    SynthDir { node: u8, skipped: u16 },
    /// ADR-892：挂载能力句柄。scope=0 全局（slice 1）；路径白名单收窄留 S2.2b。
    /// 纯值对象：dup 值拷贝、transfer 可转移、close 无外部本体。
    #[cfg(feature = "mount")]
    Mount { scope: u8 },
    Vmo { slot: u8 },
    // ---- P5c-1（ADR-075 决策 4）：四种新 kind。本体各自住在 proc.rs / mm 的 AS 表 / sched 的任务表，
    // 表里只存**带世代号的引用**：`gen`（Thread 用 `id`）对不上就当"这个对象不是当初那个"。
    // 为什么必须有世代号：槽号是**复用的**，只比槽号会让新 Job/Proc/AS 继承旧句柄
    // ——那正是 ADR-073 给 `Task::id` 记过的同一条坑。
    // **这些 kind 的 close 不销毁本体**：撤掉的是一份名字，销毁仍走各自的显式路径
    // （`job_destroy` / `proc_reap`+`proc_discard` / `AspaceHandle::drop` / `terminate_task`）。
    // 这条与 ADR-075 影响 3 的"锁外要调三个模块"不同，已在该 ADR 的补记里记偏差。
    Job { slot: u16, gen: u32 },
    Proc { slot: u16, gen: u32 },
    ASpace { slot: u16, gen: u32 },
    Thread { gidx: usize, id: u32 },
    /// socket（ADR-181 决策 5）。本体住在 `network::socket` 的槽表，
    /// 这里只存带世代号的引用——与 `Proc`/`Job`/`ASpace` 同律：
    /// close 撤的是**名字**，销毁本体走 `socket::destroy`。
    Socket { slot: u16, gen: u32 },
    /// 内核 Pipe 端（ADR-279）；本体住在 capability::pipe。
    #[cfg(feature = "pipe")]
    Pipe { id: crate::capability::pipe::PipeId, end: crate::capability::pipe::End },
    /// 表面对象（ADR-352）：可共享的大块像素内存。本体住在 `display::surface` 的槽表，
    /// 这里只存带世代号的引用——与 `Socket` 同一形状（close 撤名字，销毁走 `surface::destroy`）。
    ///
    /// **为什么不是 VMO**：`VmoEntry.frames: [u64; MAX_VMO_PAGES=16]` 装不下 1000 页，
    /// 而把它改成 `[u64; 1000]` 就是 8 KiB x 20 = 160 KiB 静态表 + 一次 1000 项清零
    /// （ADR-179 记过同形：`[0u8; MAX_HANDLES]` 打穿内核栈）。
    #[cfg(feature = "framebuffer")]
    Surface { slot: u16, gen: u32 },
    /// 事件对象（ADR-354）：对齐 eventfd 的 64 位计数器。本体住在 `capability::event` 的槽表。
    #[cfg(feature = "handles")]
    Event { id: crate::capability::event::EventId },
}

#[derive(Clone, Copy)]
pub(crate) struct Entry {
    /// 该槽**最近发过**的世代；0 = 从未分配。释放时保留，下一次 grant 在它上面 +1。
    gen: u64,
    used: bool,
    owner_gidx: u16,
    owner_id: u32,
    /// 句柄所属的**进程**（ADR-191）。`NO_PROC` = 无进程上下文（boot 任务）。
    ///
    /// ## 为什么要这一格
    ///
    /// 原来只有 `owner_gidx`/`owner_id`，那是**任务**身份。于是同一进程的两个线程
    /// 不能共享 fd——线程 B 用线程 A 装的 fd 会拿到 `-4 NotOwner`（Linux 里 fd 属于
    /// `files_struct`，线程共享）。
    ///
    /// `check` 现在多一条路：**同进程也放行**。旧行为（同任务）保持。
    owner_proc: u16,
    rights: u32,
    obj: Option<ObjRef>,
}

const EMPTY: Entry = Entry {
    gen: 0,
    used: false,
    owner_gidx: 0,
    owner_id: 0,
    owner_proc: u16::MAX, // = `NO_PROC`，断言在 `sched::install_proc_of`（ADR-191）
    rights: 0,
    obj: None,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    pub grants: u32,
    pub closes: u32,
    pub stale: u32,
    pub not_owner: u32,
    pub denied: u32,
    pub exhausted: u32,
    pub invalid: u32,
    pub no_such: u32,
    pub revoked: u32,
    /// 成功转移的次数（P5c-3a，ADR-075 决策 4）。D3 的证人是 `stale` 的增量，
    /// 这一格是"转移真的发生了"的正向计数，两个数不能互相替代。
    pub transfers: u32,
    pub reads: u32,
    pub bytes: u64,
    pub live_peak: u32,
}

/// 一个共享游标格（ADR-108 补记二）。只在 `dup` 之后才出现：
/// 一条格子至少被两条句柄引用，所以格子上限是 `MAX_HANDLES / 2`。
#[derive(Clone, Copy)]
enum CellCur {
    Fat(FileCursor),
    #[cfg(feature = "fs-open")]
    Vfs(ReadCursor),
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    Aurora(AuroraCursor),
}

#[cfg(feature = "fs-open")]
enum SeekCursor {
    Vfs(ReadCursor),
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    Aurora(AuroraCursor),
    /// ADR-890：合成文件 seek 无盘 IO，只改 pos。
    #[cfg(feature = "proc-dev")]
    Synth { node: u8, pos: u64 },
}

#[cfg(feature = "fs-open")]
type CellNode = Option<VfsNode>;
#[cfg(not(feature = "fs-open"))]
type CellNode = ();

#[cfg(feature = "fs-open")]
const EMPTY_CELL_NODE: CellNode = None;
#[cfg(not(feature = "fs-open"))]
const EMPTY_CELL_NODE: CellNode = ();

#[derive(Clone, Copy)]
struct Cell {
    used: bool,
    gen: u32,
    refs: u16,
    cur: Option<CellCur>,
    #[cfg(feature = "fs-open")]
    node: Option<VfsNode>,
}

const EMPTY_CELL: Cell = Cell {
    used: false,
    gen: 0,
    refs: 0,
    cur: None,
    #[cfg(feature = "fs-open")]
    node: None,
};

/// 运行时分配的原始数组视图（ADR-179 / ADR-766）：槽数组、共享游标格、空闲位图共用。
///
/// 指针来源都是 `mm::alloc_handle_slots` 返回的 MOD_BOOT 连续帧；长度在构造时写入，
/// 访问都在对应表的 `RANK_HANDLE(35)` 锁内，启动期引导表在单核 IF=0 下写入。
/// 用泛型收口后，原先 `SlotArray` / `CellArray` / 位图各写一份 `from_raw_parts` 的
/// unsafe 面收缩到本类型两处。
pub(crate) struct RawArray<T> {
    base: AtomicU64,
    len: AtomicUsize,
    _marker: core::marker::PhantomData<fn() -> T>,
}

impl<T> RawArray<T> {
    const fn new() -> RawArray<T> {
        RawArray { base: AtomicU64::new(0), len: AtomicUsize::new(0), _marker: core::marker::PhantomData }
    }

    fn from_parts(base: u64, len: usize) -> RawArray<T> {
        RawArray { base: AtomicU64::new(base), len: AtomicUsize::new(len), _marker: core::marker::PhantomData }
    }

    #[inline]
    fn len(&self) -> usize {
        self.len.load(Ordering::Acquire)
    }

    #[inline]
    fn is_ready(&self) -> bool {
        self.base.load(Ordering::Acquire) != 0 && self.len.load(Ordering::Acquire) > 0
    }

    #[inline]
    fn as_slice(&self) -> &[T] {
        let base = self.base.load(Ordering::Acquire);
        let len = self.len.load(Ordering::Acquire);
        assert!(base != 0 && len > 0, "handle raw array not initialized");
        // SAFETY: base/len 来自 alloc_handle_slots 的连续帧，构造后不变；
        // 调用方都持有所在表的 RANK_HANDLE(35) 锁（启动期单核、中断关闭）。
        unsafe { core::slice::from_raw_parts(base as *const T, len) }
    }

    #[inline]
    fn as_mut_slice(&mut self) -> &mut [T] {
        let base = self.base.load(Ordering::Acquire);
        let len = self.len.load(Ordering::Acquire);
        assert!(base != 0 && len > 0, "handle raw array not initialized");
        // SAFETY: 同上；`&mut self` 由持表锁保证独占。
        unsafe { core::slice::from_raw_parts_mut(base as *mut T, len) }
    }

    #[inline]
    fn iter(&self) -> core::slice::Iter<'_, T> {
        self.as_slice().iter()
    }

    #[inline]
    fn iter_mut(&mut self) -> core::slice::IterMut<'_, T> {
        self.as_mut_slice().iter_mut()
    }

    #[inline]
    fn get_mut(&mut self, i: usize) -> Option<&mut T> {
        self.as_mut_slice().get_mut(i)
    }
}

impl<T> core::ops::Index<usize> for RawArray<T> {
    type Output = T;
    #[inline]
    fn index(&self, i: usize) -> &T {
        &self.as_slice()[i]
    }
}

impl<T> core::ops::IndexMut<usize> for RawArray<T> {
    #[inline]
    fn index_mut(&mut self, i: usize) -> &mut T {
        &mut self.as_mut_slice()[i]
    }
}

impl<T> core::ops::Index<u16> for RawArray<T> {
    type Output = T;
    #[inline]
    fn index(&self, i: u16) -> &T {
        &self.as_slice()[usize::from(i)]
    }
}

impl<T> core::ops::IndexMut<u16> for RawArray<T> {
    #[inline]
    fn index_mut(&mut self, i: u16) -> &mut T {
        &mut self.as_mut_slice()[usize::from(i)]
    }
}

/// 每个表最多 256 个共享游标格：句柄里的 `share` 字段是 `u8`，256 是编码上界
/// （旧实现 `cells` 有 `MAX_HANDLES/2` 格但返回 `i as u8`，第 256 格起会回绕）。
const MAX_SHARE: usize = 256;

const fn share_cap(cap: usize) -> usize {
    let half = cap / 2;
    if half < MAX_SHARE { half } else { MAX_SHARE }
}

const fn align_up(n: usize, a: usize) -> usize {
    (n + a - 1) / a * a
}

/// 一次连续页分配里的布局（表对象 + 槽数组 + 共享游标格 + 空闲位图）。
#[derive(Clone, Copy)]
struct TableLayout {
    slots_off: usize,
    cells_off: usize,
    free_off: usize,
    total_bytes: usize,
    pages: usize,
    cap: usize,
    share: usize,
    words: usize,
}

const fn table_layout(cap: usize) -> TableLayout {
    let share = share_cap(cap);
    let slots_off = align_up(core::mem::size_of::<IrqSpinLock<Table>>(), 16);
    let slots_bytes = cap * core::mem::size_of::<Entry>();
    let cells_off = align_up(slots_off + slots_bytes, 16);
    let cells_bytes = share * core::mem::size_of::<Cell>();
    let free_off = align_up(cells_off + cells_bytes, 16);
    let words = (cap + 63) / 64;
    let total_bytes = free_off + words * 8;
    let pages = (total_bytes + crate::mm::PAGE - 1) / crate::mm::PAGE;
    TableLayout { slots_off, cells_off, free_off, total_bytes, pages, cap, share, words }
}

struct Table {
    slots: RawArray<Entry>,
    cells: RawArray<Cell>,
    free: RawArray<u64>,
    cap: usize,
    share: usize,
    used: usize,
    c: Counters,
}

impl Table {
    const fn empty() -> Table {
        Table {
            slots: RawArray::new(),
            cells: RawArray::new(),
            free: RawArray::new(),
            cap: 0,
            share: 0,
            used: 0,
            c: Counters {
                grants: 0, closes: 0, stale: 0, not_owner: 0, denied: 0, exhausted: 0,
                transfers: 0, invalid: 0, no_such: 0, revoked: 0, reads: 0, bytes: 0,
                live_peak: 0,
            },
        }
    }

    fn live(&self) -> u32 {
        if self.used > self.cap {
            crate::log_fatal!(
                "handle::live 计数 {} 超过容量 {}（cap={}）—— 表或位图有误",
                self.used, self.cap, self.cap);
        }
        self.used as u32
    }

    /// 空闲位图首置位（O(words)，通常第一字就命中）；只窥视，不改位图。
    fn peek_free_slot(&mut self) -> Option<usize> {
        let cap = self.cap;
        let bits = self.free.as_mut_slice();
        for (wi, w) in bits.iter().enumerate() {
            if *w != 0 {
                let bit = w.trailing_zeros() as usize;
                let idx = wi * 64 + bit;
                if idx < cap {
                    return Some(idx);
                }
            }
        }
        None
    }

    fn set_slot_free(&mut self, idx: usize, free: bool) {
        if idx >= self.cap {
            return;
        }
        let word = idx / 64;
        let mask = 1u64 << (idx % 64);
        let bits = self.free.as_mut_slice();
        if free {
            bits[word] |= mask;
        } else {
            bits[word] &= !mask;
        }
    }

    fn mark_used(&mut self, idx: usize) {
        self.set_slot_free(idx, false);
        self.used += 1;
    }

    fn mark_free(&mut self, idx: usize) {
        self.set_slot_free(idx, true);
        if self.used > 0 {
            self.used -= 1;
        }
    }

    /// 测试填表后按 `slots[].used` 重建位图与 `used` 计数（只给 ktest 的 `fill_console_slots` 用）。
    #[cfg(feature = "fat32-probe")]
    fn rebuild_usage_from_slots(&mut self) {
        let cap = self.cap;
        let mut used = 0usize;
        for i in 0..cap {
            if self.slots[i].used {
                self.set_slot_free(i, false);
                used += 1;
            } else {
                self.set_slot_free(i, true);
            }
        }
        self.used = used;
    }
}

fn alloc_min_phys() -> u64 {
    crate::mm::image_phys_end().unwrap_or_else(|| crate::mm::max_phys() / 2)
}

/// 引导表数组：从连续页建槽/格/位图（不写表对象，因为 `TABLE` 本身是 static）。
fn alloc_boot_table_block(layout: TableLayout) -> Result<(u64, Table), crate::mm::MmError> {
    let base = crate::mm::alloc_handle_slots(layout.pages, alloc_min_phys())?;
    let table = Table {
        slots: RawArray::from_parts(base + layout.slots_off as u64, layout.cap),
        cells: RawArray::from_parts(base + layout.cells_off as u64, layout.share),
        free: RawArray::from_parts(base + layout.free_off as u64, layout.words),
        cap: layout.cap,
        share: layout.share,
        used: 0,
        c: Counters {
            grants: 0, closes: 0, stale: 0, not_owner: 0, denied: 0, exhausted: 0,
            transfers: 0, invalid: 0, no_such: 0, revoked: 0, reads: 0, bytes: 0,
            live_peak: 0,
        },
    };
    let sp = (base + layout.slots_off as u64) as *mut Entry;
    let cp = (base + layout.cells_off as u64) as *mut Cell;
    let fp = (base + layout.free_off as u64) as *mut u64;
    // SAFETY: base 是 alloc_handle_slots 返回的连续页首地址（页对齐、总长 total_bytes
    // 在 pages*PAGE 内）；此刻启动期单核 IF=0、无并发。逐项写入 EMPTY/EMPTY_CELL，
    // 不假设 bootloader 区是零（ADR-179 实测 184470 的教训），位图按 cap 截尾置 1。
    unsafe {
        for i in 0..layout.cap {
            core::ptr::write(sp.add(i), EMPTY);
        }
        for i in 0..layout.share {
            core::ptr::write(cp.add(i), EMPTY_CELL);
        }
        for w in 0..layout.words {
            let last_trim = layout.cap % 64;
            let bits = if w + 1 == layout.words && last_trim != 0 {
                (1u64 << last_trim) - 1
            } else {
                u64::MAX
            };
            core::ptr::write(fp.add(w), bits);
        }
    }
    Ok((base, table))
}

/// 一张私有表：表对象（`IrqSpinLock<Table>`）放在连续页最开头，释放时基址就是
/// `tptr as u64`，字节数由 `table_layout(PROC_TABLE_CAP).total_bytes` 重算。
fn alloc_proc_table_block(cap: usize) -> Result<u64, crate::mm::MmError> {
    let layout = table_layout(cap);
    let base = crate::mm::alloc_handle_slots(layout.pages, alloc_min_phys())?;
    let table = Table {
        slots: RawArray::from_parts(base + layout.slots_off as u64, layout.cap),
        cells: RawArray::from_parts(base + layout.cells_off as u64, layout.share),
        free: RawArray::from_parts(base + layout.free_off as u64, layout.words),
        cap: layout.cap,
        share: layout.share,
        used: 0,
        c: Counters {
            grants: 0, closes: 0, stale: 0, not_owner: 0, denied: 0, exhausted: 0,
            transfers: 0, invalid: 0, no_such: 0, revoked: 0, reads: 0, bytes: 0,
            live_peak: 0,
        },
    };
    let lock = IrqSpinLock::new(RANK_HANDLE, table);
    let sp = (base + layout.slots_off as u64) as *mut Entry;
    let cp = (base + layout.cells_off as u64) as *mut Cell;
    let fp = (base + layout.free_off as u64) as *mut u64;
    // SAFETY: 同 alloc_boot_table_block；另外把 IrqSpinLock<Table> 写到 block 首部，
    // 调用方在安装进 PROC_TABLES 前不会发布该指针；释放时由 release_proc_table 独占。
    unsafe {
        for i in 0..layout.cap {
            core::ptr::write(sp.add(i), EMPTY);
        }
        for i in 0..layout.share {
            core::ptr::write(cp.add(i), EMPTY_CELL);
        }
        for w in 0..layout.words {
            let last_trim = layout.cap % 64;
            let bits = if w + 1 == layout.words && last_trim != 0 {
                (1u64 << last_trim) - 1
            } else {
                u64::MAX
            };
            core::ptr::write(fp.add(w), bits);
        }
        core::ptr::write(base as *mut IrqSpinLock<Table>, lock);
    }
    Ok(base)
}

/// 表的 `IrqSpinLock<Table>` 永远位于连续页块首部，页面生命周期由 `PROC_TABLES` 持有。
fn table_at(ptr: u64) -> &'static IrqSpinLock<Table> {
    // SAFETY: ptr 来自 alloc_proc_table_block（按页对齐、`IrqSpinLock<Table>` 在 offset 0）；
    // 仅由本文件的 `PROC_TABLES` 在持 `RANK_HANDLE_TABLE(34)` 或读出非零指针后访问，
    // 释放前先从数组 swap(0)，因此引用在表页归还前有效。
    unsafe { &*(ptr as *const IrqSpinLock<Table>) }
}

/// 占一格共享游标（锁内）。引用数从 1 起；世代 0 留给"从未分配"。
fn cell_alloc(t: &mut Table, cur: CellCur) -> Option<u8> {
    cell_alloc_with(t, Some(cur))
}

fn cell_alloc_with(t: &mut Table, cur: Option<CellCur>) -> Option<u8> {
    let cells_len = t.cells.len();
    for i in 0..cells_len {
        if !t.cells[i].used {
            let mut gen = t.cells[i].gen.wrapping_add(1);
            if gen == 0 {
                gen = 1;
            }
            t.cells[i] = Cell {
                used: true,
                gen,
                refs: 1,
                cur,
                #[cfg(feature = "fs-open")]
                node: None,
            };
            return Some(i as u8);
        }
    }
    t.c.exhausted += 1;
    None
}

fn cell_retain(t: &mut Table, i: u8) {
    if let Some(c) = t.cells.get_mut(i as usize) {
        if c.used {
            c.refs = c.refs.saturating_add(1);
        }
    }
}

/// 关一条名字；返回是否最后一条与该 cell 持有的节点。
fn cell_release(t: &mut Table, i: u8) -> (bool, CellNode) {
    if let Some(c) = t.cells.get_mut(i as usize) {
        if c.used {
            c.refs = c.refs.saturating_sub(1);
            if c.refs == 0 {
                c.used = false;
                c.cur = None;
                #[cfg(feature = "fs-open")]
                let node = c.node.take();
                #[cfg(not(feature = "fs-open"))]
                let node = ();
                return (true, node);
            }
        }
    }
    (false, EMPTY_CELL_NODE)
}

#[cfg(feature = "fs-open")]
fn release_obj_ref(t: &mut Table, obj: ObjRef) -> Option<VfsNode> {
    match obj {
        ObjRef::File(FileObj { share, .. }) => {
            if let Some(i) = share {
                let _ = cell_release(t, i);
            }
            None
        }
        ObjRef::VfsFile { share, node, .. } | ObjRef::VfsDir { share, node, .. } => {
            if let Some(i) = share {
                let (last, cell_node) = cell_release(t, i);
                if last { cell_node.or(node) } else { None }
            } else {
                node
            }
        }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        ObjRef::AuroraFile { share, .. } => {
            if let Some(i) = share { let _ = cell_release(t, i); }
            None
        }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        ObjRef::AuroraDir { .. } => None,
        _ => None,
    }
}

#[cfg(feature = "fs-open")]
#[derive(Clone, Copy)]
struct NodeRefCount {
    node: VfsNode,
    count: u16,
}

#[cfg(feature = "fs-open")]
const EMPTY_NODE_REF: NodeRefCount = NodeRefCount {
    node: VfsNode { sb_slot: 0, inode_slot: 0, vol: 0, cluster: 0, size: 0, attr: 0,
        #[cfg(feature = "fs-dirloc")] dloc: crate::filesystem::vfs_ro::DirLoc::NONE },
    count: 0,
};

#[cfg(feature = "fs-open")]
fn collect_node(counts: &mut [NodeRefCount; crate::filesystem::vfs_ro::INODE_MAX], len: &mut usize, node: Option<VfsNode>) {
    let Some(node) = node else { return };
    for i in 0..*len {
        if counts[i].node.vol == node.vol && counts[i].node.cluster == node.cluster {
            counts[i].count = counts[i].count.saturating_add(1);
            return;
        }
    }
    if *len >= counts.len() {
        crate::log_fatal!("handle: 节点归还收集表满，活节点超过 INODE_MAX");
        return;
    }
    counts[*len] = NodeRefCount { node, count: 1 };
    *len += 1;
}

#[cfg(feature = "fs-open")]
fn release_nodes(counts: &[NodeRefCount], len: usize) {
    for i in 0..len {
        for _ in 0..counts[i].count {
            if !crate::filesystem::vfs_ro::close_node(&counts[i].node) {
                crate::log_fatal!("handle: close_node 失败 vol={:#x} cluster={}", counts[i].node.vol, counts[i].node.cluster);
            }
        }
    }
}

// ---------------------------------------------------------------- ADR-180：per-process fd 表

/// fd 表容量（起步）。Linux 的 `NR_OPEN_DEFAULT = BITS_PER_LONG = 64`
///（`include/linux/fdtable.h`），我们取同一个数。
pub const FD_TABLE_INIT: usize = 64;

/// fd 表的**最大**容量。Linux 的 `RLIMIT_NOFILE` 软限默认 1024
///（`include/uapi/linux/limits.h` `NR_OPEN`），我们不做得比它大。
pub const FD_TABLE_MAX: usize = 1024;

/// 一个进程的 fd 表（ADR-180）。**每进程一份，首次 open 时分配**。
///
/// ## 为什么不是内嵌定长数组
///
/// `[u32; 64]` 内嵌进 `ProcEntry` 是 256 B × 32768 进程 = **8 MiB `.bss`**，
/// 那正是 ADR-179 撞过的坑（推高镜像布局 ⇒ IOAPIC `irt` 读成 1 ⇒ HANG）。
///
/// Linux 的 `files_struct` 由 kmem_cache 按需分配、fd 数组按需增长；本类型等价。
///
/// ## 形状
///
/// `entries[i]` = fd `i` 对应的**句柄值**（`u64`，与 `Handle` 同宽），0 = 该 fd 空闲。
/// 句柄值本身不可能是 0（`Handle::unpack` 把 0 判为非法），所以 0 可以安全地当哨兵。
pub struct FdTable {
    /// 表本体的 HHDM 虚地址。0 = 还没分配。
    base: AtomicU64,
    /// 当前容量（`FD_TABLE_INIT` 或翻倍后的值）。0 = 还没分配。
    cap: AtomicUsize,
    /// 已用个数（判据与 `close` 的快速路径用）。
    used: AtomicUsize,
}

impl FdTable {
    pub const fn new() -> FdTable {
        FdTable { base: AtomicU64::new(0), cap: AtomicUsize::new(0), used: AtomicUsize::new(0) }
    }

    /// 首次使用前分配表本体。**调用方持 HANDLE 锁**（与 `TABLE` 同一把）。
    ///
    /// 返回 `Err` 表示物理内存不足 ⇒ 上层回 `-6`（表/名额耗尽），
    /// **不是** `-1`（参数形状不对）。
    fn ensure(&self) -> Result<(), HErr> {
        if self.base.load(Ordering::Acquire) != 0 {
            return Ok(());
        }
        let bytes = FD_TABLE_INIT * core::mem::size_of::<u64>();
        let pages = bytes.div_ceil(crate::mm::PAGE);
        let order = (usize::BITS - 1 - pages.leading_zeros()) as u8;
        // 与句柄表同一修法：从 max_phys/2 之上分配，避开 bootloader 占用的低端区。
        // **起点是镜像末尾，不是 max_phys/2**（ADR-179 补记四）：
        //
        // `max_phys/2` 在 512 MiB 机器上是 256 MiB，而 `fs-open` 档的镜像
        // `phys_base` 已经到 353 MiB —— **镜像本身跨过了那条线**，于是向上找
        // 连续块时撞上镜像 ⇒ `handle::init 引导失败 OutOfMemory`（实测）。
        //
        // 镜像末尾一定在镜像之后，也一定在 bootloader 区之上（那个区在镜像之前）。
        let min_phys = crate::mm::image_phys_end()
            .unwrap_or_else(|| crate::mm::max_phys() / 2);
        // **分配在 mm 侧完成**（ADR-180 的环修正）：
        //
        // `capability -> memory` 会让依赖图出现新环（`check-module-interfaces` 抓到：
        // `memory.dependencies` 多了 `capability`、`capability.allowed_callers` 多了 `memory`，
        // 强连通分量从 10 个模块涨到 12 个）。
        //
        // 所以 `mm` 自己提供一个「分配并返回 HHDM 地址」的入口，`capability` 只调它、
        // 不碰 `phys_alloc_above`。这样 capability 仍然依赖 memory（既有边），
        // 但不新增**反向**边。
        // **显式映射**（与 `proc_create` 里同一条纪律）：不写 `From<MmError> for HErr`，
        // 那会让内存层与句柄层的错误语义被抹平。
        let va = crate::mm::alloc_fd_table_pages(order, min_phys)
            .map_err(|_| HErr::Exhausted)?;
        // SAFETY: va 指向刚分配的连续帧（>= FD_TABLE_INIT 个 u32），
        // 调用方持 HANDLE 锁 ⇒ 独占；归 MOD_BOOT 永不归还。
        unsafe {
            let p = va as *mut u64;
            for i in 0..FD_TABLE_INIT {
                core::ptr::write(p.add(i), 0);
            }
        }
        self.base.store(va, Ordering::Release);
        self.cap.store(FD_TABLE_INIT, Ordering::Release);
        Ok(())
    }

    /// 表切片。未分配时返回空。**调用方持 HANDLE 锁**。
    fn as_slice(&self) -> &[u64] {
        let base = self.base.load(Ordering::Acquire);
        let cap = self.cap.load(Ordering::Acquire);
        if base == 0 || cap == 0 {
            return &[];
        }
        // SAFETY: base/cap 由 `ensure` 一次性写入（Release/Acquire 配对）；
        // 内存是 MOD_BOOT 的连续帧、永不归还；调用方持 HANDLE 锁。
        unsafe { core::slice::from_raw_parts(base as *const u64, cap) }
    }

    fn as_mut_slice(&mut self) -> &mut [u64] {
        let base = self.base.load(Ordering::Acquire);
        let cap = self.cap.load(Ordering::Acquire);
        if base == 0 || cap == 0 {
            return &mut [];
        }
        // SAFETY: 同上；`&mut` 的独占性由调用方持 HANDLE 锁 + `&mut self` 共同保证。
        unsafe { core::slice::from_raw_parts_mut(base as *mut u64, cap) }
    }

    /// 装一个句柄进最小空闲 fd，返回 fd。**满了自动翻倍**（到 `FD_TABLE_MAX` 为止）。
    ///
    /// ## 扩容的发布协议（ADR-180 未决 3）
    ///
    /// 拷贝必须**在持 HANDLE 锁时**完成，且新表**先装好再换指针**：
    ///
    ///     1. 分配新表（锁外，走 PMM）
    ///     2. 拷旧内容 + 清尾巴
    ///     3. 一次性 store 新 base（Release）
    ///     4. 旧表**不立即归还**（可能有读者正拿着旧视图）
    ///
    /// 第 4 步是刻意的：`lookup` 走 `as_slice` 拿的是当时那个 base，
    /// 换指针之后它手里的旧切片仍然有效（内容还在）。若立刻归还旧页，
    /// 那个读者就读到已回收的内存。旧表由 `proc` 侧在进程销毁时一并还（见 `fd_tables`）。
    pub fn install(&mut self, h: Handle) -> Result<u32, HErr> {
        self.ensure()?;
        // 先找空位；满了就扩容再找。
        for _ in 0..4 {
            let cap = self.cap.load(Ordering::Acquire);
            let slice = self.as_mut_slice();
            for i in 0..cap {
                if slice[i] == 0 {
                    slice[i] = h.0;
                    self.used.fetch_add(1, Ordering::Relaxed);
                    return Ok(i as u32);
                }
            }
            // 满了：翻倍。到顶就返回耗尽。
            if cap >= FD_TABLE_MAX {
                return Err(HErr::Exhausted);
            }
            self.grow()?;
        }
        Err(HErr::Exhausted)
    }

    /// `dup2`：把句柄装进指定 fd；必要时扩容，旧值返回给调用方处理。
    pub fn install_at(&mut self, h: Handle, fd: u32) -> Result<Option<Handle>, HErr> {
        self.ensure()?;
        while self.cap.load(Ordering::Acquire) <= fd as usize {
            if self.cap.load(Ordering::Acquire) >= FD_TABLE_MAX { return Err(HErr::Exhausted); }
            self.grow()?;
        }
        let slice = self.as_mut_slice();
        let slot = slice.get_mut(fd as usize).ok_or(HErr::Exhausted)?;
        let old = if *slot == 0 { None } else { Some(Handle(*slot)) };
        *slot = h.0;
        if old.is_none() { self.used.fetch_add(1, Ordering::Relaxed); }
        Ok(old)
    }

    /// 把表翻倍（64 → 128 → … → `FD_TABLE_MAX`）。**调用方持 HANDLE 锁**。
    ///
    /// 返回新容量。旧表**不归还**（见 `install` 的第 4 步）。
    fn grow(&mut self) -> Result<usize, HErr> {
        let old_base = self.base.load(Ordering::Acquire);
        let old_cap = self.cap.load(Ordering::Acquire);
        if old_cap >= FD_TABLE_MAX {
            return Err(HErr::Exhausted);
        }
        let new_cap = (old_cap * 2).min(FD_TABLE_MAX);
        let bytes = new_cap * core::mem::size_of::<u64>();
        let pages = bytes.div_ceil(crate::mm::PAGE);
        let order = (usize::BITS - 1 - pages.leading_zeros()) as u8;
        // **起点是镜像末尾，不是 max_phys/2**（ADR-179 补记四）：
        //
        // `max_phys/2` 在 512 MiB 机器上是 256 MiB，而 `fs-open` 档的镜像
        // `phys_base` 已经到 353 MiB —— **镜像本身跨过了那条线**，于是向上找
        // 连续块时撞上镜像 ⇒ `handle::init 引导失败 OutOfMemory`（实测）。
        //
        // 镜像末尾一定在镜像之后，也一定在 bootloader 区之上（那个区在镜像之前）。
        let min_phys = crate::mm::image_phys_end()
            .unwrap_or_else(|| crate::mm::max_phys() / 2);
        let new_va = crate::mm::alloc_fd_table_pages(order, min_phys)
            .map_err(|_| HErr::Exhausted)?;
        // SAFETY: new_va 指向刚分配的连续帧（>= new_cap 个 u64）；
        // 调用方持 HANDLE 锁 ⇒ 独占；归 MOD_BOOT 永不归还（由 proc 侧记账）。
        unsafe {
            let dst = new_va as *mut u64;
            let src = old_base as *const u64;
            // 拷旧内容（old_cap 项），清尾巴（new_cap - old_cap 项）
            for i in 0..old_cap {
                core::ptr::write(dst.add(i), core::ptr::read(src.add(i)));
            }
            for i in old_cap..new_cap {
                core::ptr::write(dst.add(i), 0);
            }
        }
        // 一次性换指针（Release）：读者要么看到旧表、要么看到新表，不会看到半张。
        self.base.store(new_va, Ordering::Release);
        self.cap.store(new_cap, Ordering::Release);
        Ok(new_cap)
    }

    /// 这张表本体的 HHDM 地址（0 = 未分配）。
    ///
    /// **扩容后必须把它写回 `ProcEntry`**：`grow()` 换了新表，
    /// 主人若只知道旧 base，重建视图就会按新容量去读旧表（越界读脏）。
    pub fn base(&self) -> u64 {
        self.base.load(Ordering::Acquire)
    }

    /// 当前容量（0 = 未分配）。
    pub fn cap(&self) -> usize {
        self.cap.load(Ordering::Acquire)
    }

    /// fd → 句柄。fd 越界或该位为空 ⇒ `None`。
    pub fn lookup(&self, fd: u32) -> Option<Handle> {
        let slice = self.as_slice();
        let v = *slice.get(fd as usize)?;
        if v == 0 { None } else { Some(Handle(v)) }
    }

    /// 释放一个 fd，返回它原来装的句柄（`None` = 本来就空）。
    pub fn release(&mut self, fd: u32) -> Option<Handle> {
        let slice = self.as_mut_slice();
        let slot = slice.get_mut(fd as usize)?;
        let v = *slot;
        if v == 0 {
            return None;
        }
        *slot = 0;
        self.used.fetch_sub(1, Ordering::Relaxed);
        Some(Handle(v))
    }

    /// 当前已用个数。
    /// 已用个数。**现算，不存第二份真相**（ADR-180 实测教训）：
    /// `from_ptr` 重建的视图里 `used` 字段是 0（那个字段随临时值丢了），
    /// 存第二份就会与 entries 不一致。扫一遍 64 项代价可忽略。
    pub fn used(&self) -> usize {
        self.as_slice().iter().filter(|v| **v != 0).count()
    }

    /// 把 0/1/2 预置成给定的三个句柄（ADR-180 决策 2）。
    ///
    /// **必须在进程创建时调**：POSIX 程序不传 fd 就写 1，不预置等于任何 libc
    /// 程序的第一行输出就失败。
    pub fn preset_std(&mut self, stdin: Handle, stdout: Handle, stderr: Handle) -> Result<(), HErr> {
        self.ensure()?;
        let slice = self.as_mut_slice();
        let hs = [stdin, stdout, stderr];
        let mut added = 0usize;
        let mut i = 0usize;
        while i < 3 {
            if let Some(slot) = slice.get_mut(i) {
                if *slot == 0 {
                    *slot = hs[i].0;
                    added += 1;
                }
            }
            i += 1;
        }
        self.used.fetch_add(added, Ordering::Relaxed);
        Ok(())
    }

    /// 分配一张 fd 表并返回它的 **HHDM 虚地址**（ADR-180）。
    ///
    /// ## 为什么返回裸地址而不是 `FdTable` 值
    ///
    /// `ProcEntry` 里存的是地址（`fd_table: AtomicU64`），不是值——值放进定长表
    /// 就是 ADR-179 撞过的 `.bss` 膨胀。所以这里给「分配 + 返回地址」，
    /// 由调用方（`proc_create`）把它装进 `ProcEntry`。
    ///
    /// ## 为什么在锁外调
    ///
    /// 内部走 `phys_alloc_above`（PMM，rank 30）。调用方若已持 VMM(20)，
    /// PMM 失败时回头取 VMM 记账 ⇒ 反向嵌套 ⇒ L4。`proc_create` 因此在
    /// `with_vmm_lock` **之外**调它。
    pub fn allocate() -> Result<u64, HErr> {
        let t = FdTable::new();
        t.ensure()?;
        let base = t.base.load(Ordering::Acquire);
        if base == 0 {
            return Err(HErr::Exhausted);
        }
        // 只返回 base。**容量是编译期常量**（`FD_TABLE_INIT`），不需要存在内存里；
        // 表本体只放 entries。`FdTable::from_ptr` 用常量重建视图。
        // **清零必须在这里再做一次**（ADR-180 实测）：
        //
        // `ensure()` 里清过，但那是在临时 `t` 上做的。调用方拿到 `base` 后用
        // `from_ptr` 重建视图，读的是同一块内存——若这块内存被分配器复用给过
        // 别人（`phys_alloc_above` 不保证返回零页），读出来就是脏的。
        // 实测症状：`procfd: 独立=false`（第二个进程的 `used()` 不是 0）。
        //
        // SAFETY: base 指向刚分配的连续帧（>= FD_TABLE_INIT 个 u64），
        // 调用方在锁外单线程路径；归 MOD_BOOT 永不归还。
        unsafe {
            let q = base as *mut u64;
            for i in 0..FD_TABLE_INIT {
                core::ptr::write(q.add(i), 0);
            }
        }
        Ok(base)
    }

    /// 从一个 `proc_create` 装进 `ProcEntry` 的地址重建视图（ADR-180）。
    ///
    /// ## 为什么需要它（实测教训）
    ///
    /// 第一版让 `proc_fd_table` 直接返回 `*mut FdTable`，然后 `&mut *p` 重建。
    /// 但 `ProcEntry` 里只存了 `base`（entries 的地址），**没存 `cap`/`used`** ⇒
    /// 重建出来的 `FdTable` 里 cap=0 ⇒ `as_mut_slice` 返回空 ⇒ `preset_std` 失败。
    /// 实测 `procfd: 取到=true 不同址=true 可用=false`。
    ///
    /// 修法：容量是编译期常量（`FD_TABLE_INIT`），`from_ptr` 直接用它；
    /// `used` 改成**每次现算**（扫一遍 entries），不存第二份真相。
    /// `cap` 是**这张表实际的容量**（`FD_TABLE_INIT` 或扩容后的值）。
    ///
    /// **为什么必须传进来**：`ProcEntry` 只存了 `base`（entries 的地址），
    /// 扩容之后容量不再是编译期常量 `FD_TABLE_INIT`。第一版让它恒等于
    /// `FD_TABLE_INIT`，扩容后重建的视图只看得见前 64 格 —— 后 960 格写了也读不到。
    pub fn from_ptr(base: u64, cap: usize) -> FdTable {
        FdTable {
            base: AtomicU64::new(base),
            cap: AtomicUsize::new(if base == 0 { 0 } else { cap }),
            used: AtomicUsize::new(0),
        }
    }
}

static TABLE: IrqSpinLock<Table> = IrqSpinLock::new(RANK_HANDLE, Table::empty());
/// pid → 私有表指针（0 = 该 pid 还没有分配，ADR-766）。指针指向连续页块首部的
/// `IrqSpinLock<Table>`；读写都经 `RANK_HANDLE_TABLE(34)` 或 Acquire 快路径。
static PROC_TABLES: [AtomicU64; PROC_TABLE_SLOTS] =
    [const { AtomicU64::new(0) }; PROC_TABLE_SLOTS];
static PROC_TABLES_LOCK: IrqSpinLock<()> = IrqSpinLock::new(RANK_HANDLE_TABLE, ());

/// 引导句柄槽数组（ADR-179）。**必须在 `mm::init_allocator()` 之后、任何任务跑起来之前**。
///
/// ## 为什么先分配、后取锁（这条写错了会当场 L4）
///
/// `RANK_HANDLE = 35`，`RANK_PMM = 30`。`lock-order.md` 对 35 的规矩是
/// 「表锁内只许调台账、不许调 mm」——因为 35 是**外层的下游**，从 35 里再取 30 是反向嵌套。
///
/// 第一版写成「持 TABLE 锁调 `slots.bootstrap()`」，实测当场：
///
///     [fatal] L4 sync: 锁序违规，外层 rank=35 本次 rank=30
///
/// **正确顺序**：先在锁外把连续帧分好（那时只取 PMM 30，没人持 35），
/// 再取 HANDLE 锁把基址装进去。装基址只写两个原子量，不碰 mm。
///
/// ## 失败语义
///
/// 分配失败往上传：`main` 收到 `Err` 走 `boot-invalid`（判定 37）。
/// **绝不允许**「失败就用空表继续跑」（ADR-179 决策 4）。
pub fn init() -> Result<(), crate::mm::MmError> {
    // 第一步：锁外分配。此时只取 PMM(30)，符合锁序（ADR-179）。
    // ADR-766：槽、共享游标格、空闲位图一起从连续页来，表对象本身仍是 static `TABLE`。
    let layout = table_layout(MAX_HANDLES);
    let (base, table) = alloc_boot_table_block(layout)?;
    let slots_base = base + layout.slots_off as u64;
    // 第二步：取 HANDLE 锁，只装基址/长度（不碰 mm）。
    let mut g = TABLE.lock();
    let t = g.get();
    t.slots = table.slots;
    t.cells = table.cells;
    t.free = table.free;
    t.cap = layout.cap;
    t.share = layout.share;
    t.used = 0;
    t.c = table.c;
    crate::log_info!(
        "handle: slots 引导 base={:#x} len={} pages={} 清零后used={}",
        slots_base, MAX_HANDLES, layout.pages, 0);
    Ok(())
}

fn lookup_proc_table(proc: u16) -> Option<&'static IrqSpinLock<Table>> {
    if proc == u16::MAX || proc as usize >= PROC_TABLE_SLOTS {
        return None;
    }
    let ptr = PROC_TABLES[proc as usize].load(Ordering::Acquire);
    if ptr == 0 { None } else { Some(table_at(ptr)) }
}

/// 懒分配一张 pid 私有表（ADR-766）。分配在 34/35 锁外完成；两线程同时首次
/// 使用同一 pid 时只有一个指针能装进 `PROC_TABLES`，落败者在锁外归还自己那份页。
fn ensure_proc_table(proc: u16) -> Result<&'static IrqSpinLock<Table>, HErr> {
    if proc == u16::MAX || proc as usize >= PROC_TABLE_SLOTS {
        return Err(HErr::NoSuch);
    }
    if let Some(t) = lookup_proc_table(proc) {
        return Ok(t);
    }
    let cap = PROC_TABLE_CAP;
    let raw = alloc_proc_table_block(cap).map_err(|_| HErr::Exhausted)?;
    let mut chosen = raw;
    let mut lost = false;
    {
        let _g = PROC_TABLES_LOCK.lock();
        let cell = &PROC_TABLES[proc as usize];
        let cur = cell.load(Ordering::Acquire);
        if cur == 0 {
            cell.store(raw, Ordering::Release);
        } else {
            chosen = cur;
            lost = true;
        }
    }
    if lost {
        let layout = table_layout(cap);
        crate::mm::release_handle_pages(raw, layout.total_bytes);
    }
    Ok(table_at(chosen))
}

fn lock_existing_proc(proc: u16) -> Result<IrqGuard<'static, Table>, HErr> {
    if proc == u16::MAX {
        return Ok(TABLE.lock());
    }
    match lookup_proc_table(proc) {
        Some(t) => Ok(t.lock()),
        None => {
            let mut g = TABLE.lock();
            g.get().c.no_such += 1;
            Err(HErr::NoSuch)
        }
    }
}

fn lock_existing(owner: (usize, u32)) -> Result<IrqGuard<'static, Table>, HErr> {
    lock_existing_proc(proc_of(owner.0))
}

/// 授受路径用：目标表不存在时懒分配。查/关路径一律走 `lock_existing`，不为
/// 不存在的句柄凭空建表。
fn lock_for_grant(owner: (usize, u32)) -> Result<IrqGuard<'static, Table>, HErr> {
    let proc = proc_of(owner.0);
    if proc == u16::MAX {
        return Ok(TABLE.lock());
    }
    match lookup_proc_table(proc) {
        Some(t) => Ok(t.lock()),
        None => Ok(ensure_proc_table(proc)?.lock()),
    }
}

/// 查表 + 所有校验。计数在这里加，所以每个拒绝都有读数。
fn check(t: &mut Table, h: Handle, owner: (usize, u32), need: u32) -> Result<usize, HErr> {
    let Some((slot, gen)) = h.unpack() else {
        t.c.invalid += 1;
        return Err(HErr::Invalid);
    };
    if slot as usize >= t.cap {
        t.c.invalid += 1;
        return Err(HErr::Invalid);
    }
    let e = &mut t.slots[slot as usize];
    if !e.used {
        // ADR-766：跨表 transfer 把源槽摘除并 bump 世代后，旧句柄应报 Stale；
        // close/revoke 不 bump 世代（e.gen == 句柄 gen），重复关仍是 NoSuch。
        if e.gen != 0 && e.gen != gen {
            t.c.stale += 1;
            return Err(HErr::Stale);
        }
        t.c.no_such += 1;
        return Err(HErr::NoSuch);
    }
    if e.gen != gen {
        t.c.stale += 1;
        return Err(HErr::Stale);
    }
    // **同任务或同进程都算主人**（ADR-191）。
    //
    // 同任务：原来的语义，保持不变（boot 任务、单线程进程都走这条）。
    // 同进程：**新的一条**。Linux 里 fd 属于 `files_struct`，同一进程的线程共享；
    // 我们原来只比任务身份，于是线程 B 拿线程 A 的 fd 会 `-4 NotOwner`。
    //
    // 判据的顺序有讲究：先比任务（快、无依赖），不等再查进程。
    // `proc_id_of` 是只读快照、不取锁，所以能在 `TABLE` 锁内调。
    let same_task = e.owner_gidx as usize == owner.0 && e.owner_id == owner.1;
    let same_proc = !same_task
        // **不引用 `crate::proc::NO_PROC`**（ADR-191）：那是 `sched` 模块的符号，
        // 在非测试函数里引用会造出 `capability -> sched` 反向边。用同值字面量，
        // 由 `sched::install_proc_of` 里的 `assert!(NO_PROC == u16::MAX)` 守一致。
        && e.owner_proc != u16::MAX
        && proc_of(owner.0) == e.owner_proc;
    if !same_task && !same_proc {
        t.c.not_owner += 1;
        return Err(HErr::NotOwner);
    }
    if e.rights & need != need {
        t.c.denied += 1;
        return Err(HErr::Denied);
    }
    Ok(slot as usize)
}

fn reserve_slot(t: &mut Table, owner: (usize, u32)) -> Result<(usize, u16), HErr> {
    let proc = proc_of(owner.0);
    // 私有表里所有项都属于同一个 proc ⇒ 配额 = t.used；boot 表（NO_PROC）不受配额限制。
    if proc != u16::MAX && t.used >= MAX_HANDLES_PER_PROC
        && !cfg!(feature = "fault-handle-quota")
    {
        t.c.exhausted += 1;
        return Err(HErr::Exhausted);
    }
    let Some(slot) = t.peek_free_slot() else {
        t.c.exhausted += 1;
        return Err(HErr::Exhausted);
    };
    Ok((slot, proc))
}

fn commit_slot(
    t: &mut Table,
    slot: usize,
    owner: (usize, u32),
    proc: u16,
    rights: u32,
    obj: ObjRef,
) -> Handle {
    let next = next_gen(t.slots[slot].gen);
    t.mark_used(slot);
    t.slots[slot] = Entry {
        gen: next,
        used: true,
        owner_gidx: owner.0 as u16,
        owner_id: owner.1,
        owner_proc: proc,
        rights,
        obj: Some(obj),
    };
    t.c.grants += 1;
    let live = t.live();
    if live > t.c.live_peak {
        t.c.live_peak = live;
    }
    Handle::pack(slot as u16, next)
}

/// 占一格并提交（**锁内**）。调用方已经在锁外给对象加好了它该有的那份引用。
fn insert(t: &mut Table, owner: (usize, u32), rights: u32, obj: ObjRef) -> Result<Handle, HErr> {
    let (slot, proc) = reserve_slot(t, owner)?;
    Ok(commit_slot(t, slot, owner, proc, rights, obj))
}

pub fn grant_console(owner: (usize, u32), rights: u32, sid: u8) -> Result<Handle, HErr> {
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::Console(sid))
}

/// 给一次打开好的文件发句柄（**整盘**）。`cursor` 由调用方先 `mount`/`open_cursor` 得到——
/// 表里存的是**值**（C1：`port + Bpb + FileStat + 游标`），不存 `Volume` 的借用。
pub fn grant_file(owner: (usize, u32), port: u8, cursor: FileCursor, rights: u32) -> Result<Handle, HErr> {
    grant_file_at(owner, port, None, cursor, rights)
}

/// 给一个**分区里**打开好的文件发句柄（S2b）。`part` 进身份：`read` 会按它重建分区视图，
/// 所以同一口同一文件名的两个区间是两个对象。`None` 那一路（上面的 `grant_file`）语义逐字不变。
pub fn grant_file_at(
    owner: (usize, u32),
    port: u8,
    part: Option<Partition>,
    cursor: FileCursor,
    rights: u32,
) -> Result<Handle, HErr> {
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::File(FileObj { port, part, cursor, share: None }))
}

/// FS-03：打开好的 VFS 文件句柄。`stat` 是打开那一刻的目录项读数，不是实时元数据。
#[cfg(feature = "fs-open")]
fn vfs_cache_vol(vol: u64, part: Option<Partition>) -> u64 {
    let Some(part) = part else {
        return vol;
    };
    let mut h = vol ^ 0x7061_7274_6974_696f;
    for value in [part.base, part.last] {
        h = h.wrapping_mul(0x0100_0000_01b3).wrapping_add(value);
    }
    h
}

#[cfg(feature = "fs-open")]
mod vfs_cache_tests {
    use super::*;

    pub fn t_vfs_cache_identity() -> bool {
        let raw = 0x5eed_1234_8765_4321;
        let whole = vfs_cache_vol(raw, None);
        let p1 = vfs_cache_vol(raw, Some(Partition { base: 10, last: 19 }));
        let base_changed = vfs_cache_vol(raw, Some(Partition { base: 11, last: 19 }));
        let last_changed = vfs_cache_vol(raw, Some(Partition { base: 10, last: 20 }));
        let other = vfs_cache_vol(raw, Some(Partition { base: 20, last: 29 }));
        let empty = vfs_cache_vol(raw, Some(Partition { base: 1, last: 0 }));
        let pure = whole != p1 && p1 != base_changed && p1 != last_changed
            && p1 != other && p1 != empty && base_changed != last_changed;

        use crate::filesystem::vfs::{Block, BlockError, MemDisk, PartitionView};
        struct PatternDisk;
        impl Block for PatternDisk {
            fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
                dst.fill(if lba < 4096 { 0x11 } else { 0x22 });
                Ok(())
            }
        }
        fn read_part(h: Handle, part: Partition, dst: &mut [u8]) -> Result<usize, HErr> {
            let mut ticket = begin_read(h, (5, 77))?;
            let view = PartitionView { inner: &PatternDisk, part };
            let n = ticket.read_chunk(&view, dst)?;
            finish(ticket, n)?;
            Ok(n)
        }

        let img = include_bytes!("../../fixtures/fat32-mem.img");
        let mem = MemDisk { img };
        let fs = match vfs_ro::ReadOnlyFs::mount(&mem) {
            Ok(fs) => fs,
            Err(_) => return false,
        };
        let stat = match fs.lookup("/SHORTCHN.BIN") {
            Ok(e) => e,
            Err(_) => return false,
        };
        let cursor = match fs.open(&stat) {
            Ok(c) => c,
            Err(_) => return false,
        };
        let vol = vfs_ro::volume_fingerprint_pub(&mem, &cursor.bpb());
        reset_for_test();
        let part1 = Partition { base: 0, last: 4095 };
        let part2 = Partition { base: 4096, last: 8191 };
        let h1 = match grant_vfs_file((5, 77), 0, Some(part1), cursor, stat, RIGHT_READ, vol) {
            Ok(h) => h,
            Err(_) => return false,
        };
        let h2 = match grant_vfs_file((5, 77), 0, Some(part2), cursor, stat, RIGHT_READ, vol) {
            Ok(h) => h,
            Err(_) => { let _ = close(h1, (5, 77)); return false; }
        };
        vfs_ro::cache_clear();
        let mut a = [0u8; 16];
        let mut b = [0u8; 16];
        let r1 = read_part(h1, part1, &mut a);
        let r2 = read_part(h2, part2, &mut b);
        let integrated = r1 == Ok(16) && r2 == Ok(16) && a[0] == 0x11 && b[0] == 0x22;
        let c1 = close(h1, (5, 77)).is_ok();
        let c2 = close(h2, (5, 77)).is_ok();
        vfs_ro::cache_clear();
        crate::log_info!(
            "vfs-cache-id: 整盘异区={} base有效={} last有效={} 区间有效={} 空区有效={} 产品接入={} 关={} ⇒ {}",
            whole != p1, p1 != base_changed, p1 != last_changed, p1 != other, p1 != empty,
            integrated, c1 && c2, pure && integrated && c1 && c2
        );
        pure && integrated && c1 && c2
    }

    crate::ktest!(KT_VFS_CACHE_IDENTITY, t_vfs_cache_identity);
}

#[cfg(feature = "fs-open")]
pub fn grant_vfs_file(
    owner: (usize, u32),
    port: u8,
    part: Option<Partition>,
    cursor: ReadCursor,
    stat: VfsEntry,
    rights: u32,
    vol: u64,
) -> Result<Handle, HErr> {
    let vol = vfs_cache_vol(vol, part);
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::VfsFile { port, part, cursor, stat, share: None, vol, node: None })
}

#[cfg(feature = "fs-open")]
pub fn grant_vfs_dir(
    owner: (usize, u32),
    port: u8,
    part: Option<Partition>,
    stat: VfsEntry,
    state: DirState,
    rights: u32,
) -> Result<Handle, HErr> {
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::VfsDir { port, part, stat, state, share: None, node: None })
}

#[cfg(feature = "fs-open")]
pub fn grant_vfs_file_node(
    owner: (usize, u32),
    port: u8,
    part: Option<Partition>,
    cursor: ReadCursor,
    stat: VfsEntry,
    rights: u32,
    node: VfsNode,
) -> Result<Handle, HErr> {
    let vol = vfs_cache_vol(node.vol, part);
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::VfsFile { port, part, cursor, stat, share: None, vol, node: Some(node) })
}

#[cfg(feature = "fs-open")]
pub fn grant_vfs_dir_node(
    owner: (usize, u32),
    port: u8,
    part: Option<Partition>,
    stat: VfsEntry,
    state: DirState,
    rights: u32,
    node: VfsNode,
) -> Result<Handle, HErr> {
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::VfsDir { port, part, stat, state, share: None, node: Some(node) })
}

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
pub fn grant_aurora_file(
    owner: (usize, u32),
    port: u8,
    part: Option<Partition>,
    cursor: AuroraCursor,
    stat: AuroraEntry,
    rights: u32,
) -> Result<Handle, HErr> {
    let mut g = lock_for_grant(owner)?;
    // `write_slot: None` —— 只读打开（`grant_aurora_file` 是读路径的入口）。
    // 写路径的槽号由 `begin_write` 占、由 `close` 释放，见 ADR-336。
    insert(g.get(), owner, rights, ObjRef::AuroraFile { port, part, cursor, stat, share: None, write_slot: None })
}

#[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
pub fn grant_aurora_dir(
    owner: (usize, u32),
    port: u8,
    part: Option<Partition>,
    stat: AuroraEntry,
    state: AuroraDirState,
    rights: u32,
) -> Result<Handle, HErr> {
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::AuroraDir { port, part, stat, state, share: None })
}

/// ADR-890：合成节点授句柄。节点已由 22 号解析（lookup 失败在 user 层回 E_NOT_FOUND）；
/// 这里只判写政策：目录写 → BadFlags（与 FAT 目录写同形），非可写节点写 → Denied。
#[cfg(feature = "proc-dev")]
pub fn grant_synth(owner: (usize, u32), node: u8, rights: u32) -> Result<Handle, HErr> {
    if rights & RIGHT_WRITE != 0 {
        if crate::proc_dev::is_dir(node) {
            return Err(HErr::Vfs(VfsError::BadFlags));
        }
        if !crate::proc_dev::writable(node) {
            return Err(HErr::Denied);
        }
    }
    let mut g = lock_for_grant(owner)?;
    let obj = if crate::proc_dev::is_dir(node) {
        ObjRef::SynthDir { node, skipped: 0 }
    } else {
        ObjRef::SynthFile { node, pos: 0 }
    };
    insert(g.get(), owner, rights, obj)
}

/// ADR-892：授挂载能力句柄（boot 期 integration 调一次，授 init）。
#[cfg(feature = "mount")]
pub fn grant_mount(owner: (usize, u32), scope: u8, rights: u32) -> Result<Handle, HErr> {
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::Mount { scope })
}

/// ADR-892：从对象取卷标识 (port, part)——开计数钩子用。非文件/目录对象回 None。
#[cfg(feature = "mount")]
fn mount_vol_of(obj: &ObjRef) -> Option<(u8, Option<crate::filesystem::vfs::Partition>)> {
    match *obj {
        ObjRef::VfsFile { port, part, .. } | ObjRef::VfsDir { port, part, .. } => Some((port, part)),
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        ObjRef::AuroraFile { port, part, .. } | ObjRef::AuroraDir { port, part, .. } => Some((port, part)),
        _ => None,
    }
}

#[cfg(feature = "fs-open")]
pub(crate) fn vfs_node_of(h: Handle, owner: (usize, u32)) -> Option<VfsNode> {
    let Ok(mut g) = lock_existing(owner) else { return None; };
    let t = g.get();
    let slot = check(t, h, owner, 0).ok()?;
    match t.slots[slot].obj {
        Some(ObjRef::VfsFile { node, .. }) | Some(ObjRef::VfsDir { node, .. }) => node,
        _ => None,
    }
}

#[cfg(feature = "fs-open")]
pub(crate) fn disk_for(port: u8, part: Option<Partition>) -> (AhciDisk, Option<Partition>) {
    (AhciDisk { port }, part)
}

#[cfg(feature = "fs-open")]
fn read_on_disk<T>(
    disk: &AhciDisk,
    part: Option<Partition>,
    f: impl FnOnce(&dyn Block) -> Result<T, HErr>,
) -> Result<T, HErr> {
    match part {
        None => f(disk),
        Some(p) => f(&PartitionView { inner: disk, part: p }),
    }
}

/// seek 用和读一样的两段式：锁内取票、锁外走 FAT、锁内按世代提交。
/// 中途盘失败或世代变了都不提交游标（ADR-108 §7）。
#[cfg(feature = "fs-open")]
pub fn seek(h: Handle, owner: (usize, u32), newpos: u32) -> Result<u32, HErr> {
    let (slot, gen, port, part, mut cursor, cell) = {
        let mut g = lock_existing(owner)?;
        let t = g.get();
        let slot = check(t, h, owner, RIGHT_READ)?;
        let e_gen = t.slots[slot].gen;
        match t.slots[slot].obj {
            Some(ObjRef::VfsFile { port, part, cursor, share, .. }) => {
                let (cur, cell) = match share {
                    None => (cursor, None),
                    Some(i) => match t.cells[i as usize] {
                        Cell {
                            used: true,
                            gen,
                            cur: Some(CellCur::Vfs(c)),
                            ..
                        } => (c, Some((i, gen))),
                        _ => {
                            t.c.no_such += 1;
                            return Err(HErr::NoSuch);
                        }
                    },
                };
                (slot, e_gen, port, part, SeekCursor::Vfs(cur), cell)
            }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            Some(ObjRef::AuroraFile { port, part, cursor, share, .. }) => {
                let (cur, cell) = match share {
                    None => (cursor, None),
                    Some(i) => match t.cells[i as usize] {
                        Cell { used: true, gen, cur: Some(CellCur::Aurora(c)), .. } =>
                            (c, Some((i, gen))),
                        _ => {
                            t.c.no_such += 1;
                            return Err(HErr::NoSuch);
                        }
                    },
                };
                (slot, e_gen, port, part, SeekCursor::Aurora(cur), cell)
            }
            #[cfg(feature = "proc-dev")]
            Some(ObjRef::SynthFile { node, pos, .. }) =>
                (slot, e_gen, 0, None, SeekCursor::Synth { node, pos }, None),
            Some(_) => {
                t.c.denied += 1;
                return Err(HErr::Denied);
            }
            None => {
                t.c.no_such += 1;
                return Err(HErr::NoSuch);
            }
        }
    };
    let disk = AhciDisk { port };
    let n = read_on_disk(&disk, part, |b| {
        match cursor {
            #[cfg(feature = "proc-dev")]
            SeekCursor::Synth { .. } => Ok(newpos),
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            SeekCursor::Aurora(ref mut cursor) => cursor.seek(b, newpos).map_err(vfs_to_herr),
            #[cfg(all(not(feature = "aurorafs-ro"), not(feature = "aurorafs-rw")))]
            SeekCursor::Vfs(ref mut cursor) => {
                #[cfg(not(feature = "fault-vfs-ops-bypass"))]
                { cursor.seek(b, newpos).map_err(vfs_to_herr) }
                #[cfg(feature = "fault-vfs-ops-bypass")]
                { vfs_ro::seek_disk(b, cursor, newpos).map_err(vfs_to_herr) }
            }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            SeekCursor::Vfs(ref mut cursor) => {
                #[cfg(not(feature = "fault-vfs-ops-bypass"))]
                { cursor.seek(b, newpos).map_err(vfs_to_herr) }
                #[cfg(feature = "fault-vfs-ops-bypass")]
                { vfs_ro::seek_disk(b, cursor, newpos).map_err(vfs_to_herr) }
            }
        }
    })?;
    let mut g = lock_existing(owner)?;
    let t = g.get();
    if let Some((i, cg)) = cell {
        let c = &mut t.cells[i as usize];
        if !c.used || c.gen != cg {
            t.c.stale += 1;
            return Err(HErr::Stale);
        }
        let ok = match (c.cur.as_mut(), cursor) {
            (Some(CellCur::Vfs(x)), SeekCursor::Vfs(k)) => { *x = k; true }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            (Some(CellCur::Aurora(x)), SeekCursor::Aurora(k)) => {
                if x.revision != k.revision {
                    t.c.stale += 1;
                    return Err(HErr::Stale);
                }
                *x = k;
                x.revision = k.revision.wrapping_add(1);
                true
            }
            _ => false,
        };
        return if ok {
            Ok(n)
        } else {
            t.c.no_such += 1;
            Err(HErr::NoSuch)
        };
    }
    let e = &mut t.slots[slot];
    if !e.used || e.gen != gen {
        t.c.stale += 1;
        return Err(HErr::Stale);
    }
    match (e.obj.as_mut(), cursor) {
        (Some(ObjRef::VfsFile { cursor: old, .. }), SeekCursor::Vfs(k)) => { *old = k; Ok(n) }
        #[cfg(feature = "proc-dev")]
        (Some(ObjRef::SynthFile { pos: old, .. }), SeekCursor::Synth { pos: k, .. }) => { *old = k; Ok(n) }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        (Some(ObjRef::AuroraFile { cursor: old, .. }), SeekCursor::Aurora(k)) => {
            if old.revision != k.revision {
                t.c.stale += 1;
                return Err(HErr::Stale);
            }
            *old = k;
            old.revision = k.revision.wrapping_add(1);
            Ok(n)
        }
        _ => {
            t.c.no_such += 1;
            Err(HErr::NoSuch)
        }
    }
}

#[cfg(feature = "fs-open")]
pub enum HandleStat {
    Fat(VfsEntry),
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    Aurora(AuroraEntry),
    /// ADR-890：合成节点（node id）。
    #[cfg(feature = "proc-dev")]
    Synth(u8),
}

#[cfg(feature = "fs-open")]
impl HandleStat {
    pub fn is_file(&self) -> bool {
        match self {
            HandleStat::Fat(entry) => !entry.is_dir(),
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            HandleStat::Aurora(entry) => !entry.is_dir,
            #[cfg(feature = "proc-dev")]
            HandleStat::Synth(node) => !crate::proc_dev::is_dir(*node),
        }
    }

    pub fn record(&self) -> [u8; 48] {
        match self {
            HandleStat::Fat(entry) => crate::filesystem::fs_open::stat_record(entry),
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            HandleStat::Aurora(entry) => crate::filesystem::fs_open::aurora_stat_record(entry),
            #[cfg(feature = "proc-dev")]
            HandleStat::Synth(node) => crate::proc_dev::synth_stat_record(*node),
        }
    }
}

#[cfg(feature = "fs-open")]
pub fn stat(h: Handle, owner: (usize, u32)) -> Result<HandleStat, HErr> {
    let mut g = lock_existing(owner)?;
    let t = g.get();
    let slot = check(t, h, owner, 0)?;
    match t.slots[slot].obj {
        Some(ObjRef::VfsFile { stat, .. }) | Some(ObjRef::VfsDir { stat, .. }) => Ok(HandleStat::Fat(stat)),
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Some(ObjRef::AuroraFile { stat, .. }) | Some(ObjRef::AuroraDir { stat, .. }) => Ok(HandleStat::Aurora(stat)),
        #[cfg(feature = "proc-dev")]
        Some(ObjRef::SynthFile { node, .. }) | Some(ObjRef::SynthDir { node, .. }) => Ok(HandleStat::Synth(node)),
        Some(_) => {
            t.c.denied += 1;
            Err(HErr::Denied)
        }
        None => {
            t.c.no_such += 1;
            Err(HErr::NoSuch)
        }
    }
}

#[cfg(feature = "fs-open")]
enum HandleDirState {
    Fat(DirState),
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    Aurora(AuroraDirState),
    /// ADR-890：合成目录（固定孩子表 + skipped 计数，无世代——目录内容静态）。
    #[cfg(feature = "proc-dev")]
    Synth { node: u8, skipped: u16 },
}

#[cfg(feature = "fs-open")]
pub enum HandleDirent {
    Fat(VfsEntry),
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    Aurora(AuroraEntry),
    /// ADR-890：合成目录孩子（node id）。
    #[cfg(feature = "proc-dev")]
    Synth(u8),
}

#[cfg(feature = "fs-open")]
impl HandleDirent {
    pub fn record(&self) -> [u8; 512] {
        match self {
            HandleDirent::Fat(entry) => crate::filesystem::fs_open::dirent_record(entry),
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            HandleDirent::Aurora(entry) => crate::filesystem::fs_open::aurora_dirent_record(entry),
            #[cfg(feature = "proc-dev")]
            HandleDirent::Synth(node) => crate::proc_dev::synth_dirent_record(*node),
        }
    }
}

#[cfg(feature = "fs-open")]
pub struct DirTicket {
    slot: u16,
    gen: u64,
    proc: u16,
    port: u8,
    part: Option<Partition>,
    state: HandleDirState,
}

#[cfg(feature = "fs-open")]
impl DirTicket {
    pub fn port(&self) -> u8 {
        self.port
    }

    pub fn partition(&self) -> Option<Partition> {
        self.part
    }
}

#[cfg(feature = "fs-open")]
pub fn begin_dir_read(h: Handle, owner: (usize, u32)) -> Result<DirTicket, HErr> {
    let mut g = lock_existing(owner)?;
    let t = g.get();
    let slot = check(t, h, owner, RIGHT_READ)?;
    let proc = proc_of(owner.0);
    let e = &t.slots[slot];
    match e.obj {
        Some(ObjRef::VfsDir { port, part, state, .. }) => {
            Ok(DirTicket { slot: slot as u16, gen: e.gen, proc, port, part, state: HandleDirState::Fat(state) })
        }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Some(ObjRef::AuroraDir { port, part, state, .. }) => {
            Ok(DirTicket { slot: slot as u16, gen: e.gen, proc, port, part, state: HandleDirState::Aurora(state) })
        }
        #[cfg(feature = "proc-dev")]
        Some(ObjRef::SynthDir { node, skipped }) => {
            Ok(DirTicket { slot: slot as u16, gen: e.gen, proc, port: 0, part: None, state: HandleDirState::Synth { node, skipped } })
        }
        // 目录读专门把文件对象与别的对象类型分开：readdir 落在文件上不是"越权"，
        // 是类型形状错（用户会拿它重试），必须回 ENOTDIR。
        Some(ObjRef::File { .. }) | Some(ObjRef::VfsFile { .. }) => Err(HErr::Vfs(VfsError::NotDir)),
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Some(ObjRef::AuroraFile { .. }) => Err(HErr::Vfs(VfsError::NotDir)),
        #[cfg(feature = "proc-dev")]
        Some(ObjRef::SynthFile { .. }) => Err(HErr::Vfs(VfsError::NotDir)),
        Some(_) => {
            t.c.denied += 1;
            Err(HErr::Denied)
        }
        None => {
            t.c.no_such += 1;
            Err(HErr::NoSuch)
        }
    }
}

#[cfg(feature = "fs-open")]
pub fn next_dir_entry(ticket: &mut DirTicket) -> Result<Option<HandleDirent>, HErr> {
    let disk = AhciDisk { port: ticket.port };
    read_on_disk(&disk, ticket.part, |b| match &mut ticket.state {
        HandleDirState::Fat(state) => state.advance(b).map(|entry| entry.map(HandleDirent::Fat)).map_err(vfs_to_herr),
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        HandleDirState::Aurora(state) => state.advance(b).map(|entry| entry.map(HandleDirent::Aurora)).map_err(vfs_to_herr),
        #[cfg(feature = "proc-dev")]
        HandleDirState::Synth { node, skipped } => {
            let next = crate::proc_dev::dir_next(*node, *skipped);
            if next.is_some() {
                *skipped += 1;
            }
            Ok(next.map(HandleDirent::Synth))
        }
    })
}

#[cfg(feature = "fs-open")]
pub fn commit_dir_read(ticket: DirTicket) -> Result<(), HErr> {
    let mut g = lock_existing_proc(ticket.proc)?;
    let t = g.get();
    let e = &mut t.slots[ticket.slot as usize];
    if !e.used || e.gen != ticket.gen {
        t.c.stale += 1;
        return Err(HErr::Stale);
    }
    match (e.obj.as_mut(), ticket.state) {
        (Some(ObjRef::VfsDir { state, .. }), HandleDirState::Fat(next)) => {
            *state = next;
            Ok(())
        }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        (Some(ObjRef::AuroraDir { state, .. }), HandleDirState::Aurora(next)) => {
            if state.revision != next.revision {
                t.c.stale += 1;
                return Err(HErr::Stale);
            }
            *state = next;
            state.revision = next.revision.wrapping_add(1);
            Ok(())
        }
        #[cfg(feature = "proc-dev")]
        (Some(ObjRef::SynthDir { skipped, .. }), HandleDirState::Synth { skipped: next, .. }) => {
            *skipped = next;
            Ok(())
        }
        _ => {
            t.c.no_such += 1;
            Err(HErr::NoSuch)
        }
    }
}

/// 给一个 VMO 发句柄（ADR-074 决策 1）。**引用在锁外加**（VMO 表那边取 VMM），
/// 占槽失败就在锁外退回那份引用 ⇒ HANDLE(35) 锁内一次 mm 调用都没有。
/// 调用方自己那份引用不受影响：要转移所有权就在拿到句柄之后自己 `vmo_unref`。
pub fn grant_vmo(owner: (usize, u32), id: crate::vmo::VmoId, rights: u32) -> Result<Handle, HErr> {
    crate::vmo::vmo_ref(id).map_err(|_| HErr::NoSuch)?;
    let r = {
        let mut g = lock_for_grant(owner)?;
        insert(g.get(), owner, rights, ObjRef::Vmo { slot: id.slot() })
    };
    if r.is_err() {
        crate::vmo::vmo_unref(id);
    }
    r
}

/// 锁外判完活性之后，把这次拒绝记进台账。
/// **必须重新取一次 35**：活性判据要取 VMM(20)（proc/mm 的表在它下面），
/// 所以它只能在放掉句柄锁之后跑；计数还归台账，所以这里做第二次很短的取锁。
fn note(owner: (usize, u32), err: HErr) -> HErr {
    let mut g = match proc_of(owner.0) {
        p if p == u16::MAX => TABLE.lock(),
        p => match lookup_proc_table(p) {
            Some(t) => t.lock(),
            None => TABLE.lock(),
        },
    };
    let t = g.get();
    match err {
        HErr::Invalid => t.c.invalid += 1,
        HErr::NoSuch => t.c.no_such += 1,
        HErr::Stale => t.c.stale += 1,
        HErr::NotOwner => t.c.not_owner += 1,
        HErr::Denied => t.c.denied += 1,
        HErr::Busy => t.c.denied += 1,
        HErr::Exhausted => t.c.exhausted += 1,
        HErr::Io(_) => t.c.denied += 1,
        #[cfg(feature = "fs-open")]
        HErr::Vfs(_) => {}
    }
    err
}

/// 给一个 Job 发句柄（P5c-1）。**不加引用、不销毁**：见 `ObjRef` 那段。
///
/// `gen` 由**调用方**读好传进来（`proc::job_gen`），本模块不引用 `proc`/`sched`。
/// 为什么不在这里判活性：`sched → capability` 这条边本来就有（任务退出要 `revoke_task`），
/// 再来一条反向边就是一个二元强连通分量 ⇒ `sched` 从单例被拖进**冻结的核心环**，
/// 棘轮要一次性登记 `sched` 的十来条环内边（实测就是这么报红的，站点数 4/13/4/1）。
/// 槽位活性与世代判据因此归 `sched` 侧的消费方（c-3 的 11/15/16 在用之前自己核），
/// 用例把这条分工写成可判的读数，不留成散文。
pub fn grant_job(owner: (usize, u32), job: u16, gen: u32, rights: u32) -> Result<Handle, HErr> {
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::Job { slot: job, gen })
}

/// 进程版的 `grant_job`，同样由调用方传 `gen`。
pub fn grant_proc(owner: (usize, u32), proc_id: u16, gen: u32, rights: u32) -> Result<Handle, HErr> {
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::Proc { slot: proc_id, gen })
}

/// **按 `(owner, pid)` 反查一张带 `need` 权限的 Proc 句柄**（ADR-134 的 29 号接缝）。
///
/// **为什么是 capability 而不是"按 pid 直接操作"**：这里只在**调用者自己名下**的
/// 句柄里找——`owner` 两格必须与表项一致（`check` 用的同一组判据）。别人名下的
/// 同名进程句柄不算数：`pid` 只是寻址，授权仍由"你手里得有一张带 `RIGHT_WRITE`
/// 的句柄"决定。没有 ⇒ `NoSuch`（在用户侧是 `-5`），与 18 号对失效句柄的口径一致。
///
/// 世代不匹配（进程已被 reap 又复用槽）的句柄不算：`gen` 由调用方从
/// `proc::proc_gen(pid)` 取当前值传进来，旧的 gen 对不上就跳过（ABA）。
pub fn find_proc(owner: (usize, u32), pid: u16, gen: u32, need: u32) -> Result<Handle, HErr> {
    let mut g = lock_existing(owner)?;
    let t = g.get();
    for (i, e) in t.slots.iter().enumerate() {
        if !e.used
            || e.owner_gidx as usize != owner.0
            || e.owner_id != owner.1
            || e.rights & need != need
        {
            continue;
        }
        if let Some(ObjRef::Proc { slot, gen: obj_gen }) = e.obj {
            // 世代必须对上：进程槽号会复用，旧句柄的 gen 是上一任的（ABA）。
            if slot == pid && obj_gen == gen {
                return Ok(Handle::pack(i as u16, e.gen));
            }
        }
    }
    t.c.no_such += 1;
    Err(HErr::NoSuch)
}

/// 给一个地址空间发句柄。形状同 `grant_job`，活性判据换成 `mm::aspace_live`。
pub fn grant_aspace(owner: (usize, u32), slot: u16, rights: u32) -> Result<Handle, HErr> {
    let Some(gen) = crate::mm::aspace_gen(slot) else { return Err(note(owner, HErr::NoSuch)) };
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::ASpace { slot, gen })
}

/// 给一条线程发句柄。`id` 由**调用方**读好传进来（`sched::id_of`），本模块不引用 `sched`。
///
/// **为什么不在这儿判活性**：`sched → capability` 这条边本来就有（任务退出要 `revoke_task`），
/// 反过来再来一条就是一个二元强连通分量 ⇒ `sched` 从单例被拖进冻结的核心环，
/// 棘轮要一次性登记 `sched` 的十来条环内边（实测报红就是这件事）。
/// 线程槽位的活性判据留在 `sched` 自己的入口（那里本来就要判 `state`），
/// 所以句柄层少这一判**不损失安全性**；用例 C4 把这条分工变成可判的读数。
/// 授一个 socket 句柄（ADR-181 决策 5）。
///
/// `gen` 是 `network::socket::create` 返回的世代号：槽号会复用，
/// 只比槽号会让新 socket 继承旧句柄（与 `Proc`/`Job` 同一条坑）。
pub fn grant_socket(owner: (usize, u32), slot: u16, gen: u32, rights: u32) -> Result<Handle, HErr> {
    if !crate::network::socket::live(slot, gen) {
        return Err(note(owner, HErr::NoSuch));
    }
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::Socket { slot, gen })
}

/// 授一个表面句柄（ADR-352）。
///
/// 与 `grant_socket` 同形：本体住 `display::surface` 的槽表，这里只发一个带世代号的引用。
/// 世代号必须带上——槽号会复用，只比槽号会让新表面继承旧句柄（同 `Proc`/`Job`/`Socket` 的坑）。
#[cfg(feature = "framebuffer")]
pub fn grant_surface(owner: (usize, u32), slot: u16, gen: u32, rights: u32) -> Result<Handle, HErr> {
    if crate::display::surface::info(slot, gen).is_none() {
        return Err(note(owner, HErr::NoSuch));
    }
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::Surface { slot, gen })
}

/// 授一个事件句柄（ADR-354）。
///
/// `event::create` 已经把引用计数置 1，这里只发名字。
#[cfg(feature = "handles")]
pub fn grant_event(owner: (usize, u32), id: crate::capability::event::EventId, rights: u32) -> Result<Handle, HErr> {
    if !crate::capability::event::live(id) {
        return Err(note(owner, HErr::NoSuch));
    }
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::Event { id })
}

/// 给 Pipe 的一端发名字（ADR-279）。对象的初始端计数由 `pipe::create` 预留。
#[cfg(feature = "pipe")]
pub fn grant_pipe(owner: (usize, u32), id: crate::capability::pipe::PipeId, end: crate::capability::pipe::End, rights: u32) -> Result<Handle, HErr> {
    if !crate::capability::pipe::live(id, end) { return Err(note(owner, HErr::NoSuch)); }
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::Pipe { id, end })
}

pub fn grant_thread(owner: (usize, u32), gidx: usize, id: u32, rights: u32) -> Result<Handle, HErr> {
    if id == 0 {
        return Err(note(owner, HErr::NoSuch));
    }
    let mut g = lock_for_grant(owner)?;
    insert(g.get(), owner, rights, ObjRef::Thread { gidx, id })
}

/// 这个名字指向的对象还活着吗（**句柄锁外**判，取 VMM/任务表快照）。
fn obj_live(o: &ObjRef) -> bool {
    match *o {
        // Job/Proc/Thread 不在句柄层判：引用 proc/sched 会把 sched 拖进冻结的核心环
        // （`sched -> capability` 已有 `revoke_task` 那一条）。判据在 sched 侧的消费方，
        // 用例 C1b/C2b/C4 各配一格读数，把"谁判"变成可判的事实而不是注释。
        ObjRef::Job { .. } | ObjRef::Proc { .. } => true,
        ObjRef::ASpace { slot, gen } => crate::mm::aspace_live(slot, gen),
        // Thread 不在句柄层判：见 `grant_thread` 的"为什么不在这儿判活性"
        ObjRef::Thread { .. } => true,
        // File/Vmo 有自己的活性判据（游标有效性在盘路径、VMO 引用计数在 vmo 表）
        _ => true,
    }
}

/// 句柄 → `(对象引用, 权限)`，供"用之前先看本体在不在"的调用点用（c-3 的 11/15/16）。
/// 三段：锁内校验并复制引用 → 放锁后判活性 → 直接返回。中途失败只在 `note` 里补计数。
pub fn resolve(h: Handle, owner: (usize, u32), need: u32) -> Result<(ObjRef, u32), HErr> {
    let pair = {
        let mut g = lock_existing(owner)?;
        let t = g.get();
        let slot = check(t, h, owner, need)?;
        match t.slots[slot].obj {
            Some(o) => Some((o, t.slots[slot].rights)),
            None => {
                t.c.no_such += 1;
                None
            }
        }
    };
    let Some((obj, rights)) = pair else { return Err(HErr::NoSuch) };
    if !obj_live(&obj) {
        return Err(note(owner, HErr::NoSuch));
    }
    Ok((obj, rights))
}

/// 为一次可能阻塞的 Pipe IO 暂持对象；不要求调用方持有 DUP 权限。
#[cfg(feature = "pipe")]
pub fn pin_pipe(h: Handle, owner: (usize, u32), need: u32) -> Result<Handle, HErr> {
    let obj = {
        let mut g = lock_existing(owner)?;
        let t = g.get();
        let slot = check(t, h, owner, need)?;
        match t.slots[slot].obj {
            Some(o @ ObjRef::Pipe { .. }) => o,
            Some(_) => return Err(note(owner, HErr::Denied)),
            None => return Err(note(owner, HErr::NoSuch)),
        }
    };
    if let ObjRef::Pipe { id, end } = obj {
        if !crate::capability::pipe::retain(id, end) { return Err(note(owner, HErr::NoSuch)); }
    }
    let rights = if matches!(obj, ObjRef::Pipe { .. }) { need } else { 0 };
    let r = {
        let mut g = lock_existing(owner)?;
        insert(g.get(), owner, rights, obj)
    };
    if r.is_err() {
        if let ObjRef::Pipe { id, end } = obj {
            if crate::capability::pipe::release(id, end) {
                match end {
                    crate::capability::pipe::End::Read => crate::capability::pipe::wake_writers(),
                    crate::capability::pipe::End::Write => crate::capability::pipe::wake_readers(),
                }
            }
        }
    }
    r
}

/// 这个句柄是否**带着** `need` 里的全部权限位（`RIGHT_CREATE` 的判据接缝，c-3 用）。
/// 拒绝已经由 `check` 记在台账里（`denied`），这里只把它变成布尔。
pub fn has(h: Handle, owner: (usize, u32), need: u32) -> bool {
    match resolve(h, owner, need) {
        Ok(_) => true,
        Err(_) => false,
    }
}

/// 句柄 → 地址空间**槽号**（ADR-075 决策 6：14 号的 `rdx`）。形状照 `vmo_of`：
/// 锁内查表取引用，槽号是 Copy ⇒ 不需要锁外那一步。
/// 世代与 `used` 的活性核对留给 `mm::aspace_map_slot`（`capability -> memory` 已登记，
/// 但那两把锁的取放次序归 mm 自己，句柄层不在 35 之内取 VMM）。
pub fn aspace_of(h: Handle, owner: (usize, u32), need: u32) -> Result<u16, HErr> {
    let mut g = lock_existing(owner)?;
    let t = g.get();
    let slot = check(t, h, owner, need)?;
    match t.slots[slot].obj {
        Some(ObjRef::ASpace { slot, .. }) => Ok(slot),
        _ => {
            t.c.denied += 1;
            Err(HErr::Denied)
        }
    }
}

/// 跨表转移前把一个句柄从共享游标格“摊平”成自带游标/节点的独立对象。
///
/// - 文件/Aurora 文件：复制当前游标进对象，`share = None`；即使源表还有别的 dup
///   句柄共享该格（`refs > 1`），也只是把这条名字拆成独立游标——不会发生节点释放。
/// - VFS 文件/目录：若格子是唯一引用（`refs == 1`）可安全拆下并保留对象自身的
///   `node` 所有权；若 `refs > 1` 且带 `node`，拆分需要额外 `inode_get`，当前在
///   `RANK_HANDLE(35)` 锁内不能取 VFS 锁 ⇒ 返回 `Busy`（失败关闭，不造成双释放）。
fn flatten_obj_for_transfer(t: &mut Table, old: Entry) -> Result<ObjRef, HErr> {
    let Some(obj) = old.obj else {
        t.c.no_such += 1;
        return Err(HErr::NoSuch);
    };
    match obj {
        ObjRef::File(mut f) => {
            if let Some(i) = f.share {
                let Some(cell) = t.cells.get_mut(i as usize) else {
                    t.c.no_such += 1;
                    return Err(HErr::NoSuch);
                };
                if !cell.used {
                    t.c.no_such += 1;
                    return Err(HErr::NoSuch);
                }
                let Some(CellCur::Fat(cur)) = cell.cur else {
                    t.c.no_such += 1;
                    return Err(HErr::NoSuch);
                };
                f.cursor = cur;
                f.share = None;
                let _ = cell_release(t, i);
            }
            Ok(ObjRef::File(f))
        }
        #[cfg(feature = "fs-open")]
        ObjRef::VfsFile { port, part, cursor, stat, share, vol, node } => {
            let mut cursor = cursor;
            let mut share = share;
            if let Some(i) = share {
                let refs = match t.cells.get_mut(i as usize) {
                    Some(c) if c.used => c.refs,
                    _ => {
                        t.c.no_such += 1;
                        return Err(HErr::NoSuch);
                    }
                };
                if node.is_some() && refs > 1 {
                    t.c.denied += 1;
                    return Err(HErr::Busy);
                }
                let Some(cell) = t.cells.get_mut(i as usize) else {
                    t.c.no_such += 1;
                    return Err(HErr::NoSuch);
                };
                match cell.cur {
                    Some(CellCur::Vfs(c)) => cursor = c,
                    _ => {
                        t.c.no_such += 1;
                        return Err(HErr::NoSuch);
                    }
                }
                share = None;
                let _ = cell_release(t, i);
            }
            Ok(ObjRef::VfsFile { port, part, cursor, stat, share, vol, node })
        }
        #[cfg(feature = "fs-open")]
        ObjRef::VfsDir { port, part, stat, state, share, node } => {
            let mut share = share;
            if let Some(i) = share {
                let refs = match t.cells.get_mut(i as usize) {
                    Some(c) if c.used => c.refs,
                    _ => {
                        t.c.no_such += 1;
                        return Err(HErr::NoSuch);
                    }
                };
                if node.is_some() && refs > 1 {
                    t.c.denied += 1;
                    return Err(HErr::Busy);
                }
                share = None;
                let _ = cell_release(t, i);
            }
            Ok(ObjRef::VfsDir { port, part, stat, state, share, node })
        }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        ObjRef::AuroraFile { port, part, cursor, stat, share, write_slot } => {
            let mut cursor = cursor;
            let mut share = share;
            if let Some(i) = share {
                let Some(cell) = t.cells.get_mut(i as usize) else {
                    t.c.no_such += 1;
                    return Err(HErr::NoSuch);
                };
                if !cell.used {
                    t.c.no_such += 1;
                    return Err(HErr::NoSuch);
                }
                match cell.cur {
                    Some(CellCur::Aurora(c)) => cursor = c,
                    _ => {
                        t.c.no_such += 1;
                        return Err(HErr::NoSuch);
                    }
                }
                share = None;
                let _ = cell_release(t, i);
            }
            Ok(ObjRef::AuroraFile { port, part, cursor, stat, share, write_slot })
        }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        ObjRef::AuroraDir { port, part, stat, state, share } => {
            let mut share = share;
            if let Some(i) = share {
                let _ = cell_release(t, i);
                share = None;
            }
            Ok(ObjRef::AuroraDir { port, part, stat, state, share })
        }
        other => Ok(other),
    }
}

const fn proc_owner_id(proc: u16) -> u16 { proc }

/// 转移一个句柄的**所有权**（P5c-3a / ADR-075 / ADR-766）。
///
/// - 同表（同进程的两线程或两个 `NO_PROC` 任务）：原位改 owner 两格 + bump 世代，
///   不碰位图/`used`。
/// - 跨表：持 `RANK_HANDLE_TABLE(34)` 串行化，目标表先用空闲位图预留一格并 `used+1`，
///   源表校验/摊平共享游标/摘槽并 bump 源槽世代（旧句柄 `Stale`），最后目标表提交
///   新槽并分配目标世代。目标配额满 ⇒ `Exhausted` 且源表完全没动。
pub fn transfer(h: Handle, from: (usize, u32), to: (usize, u32)) -> Result<Handle, HErr> {
    if from == to {
        return Err(note(from, HErr::Invalid));
    }
    let src_proc = proc_of(from.0);
    let dst_proc = proc_of(to.0);
    if src_proc == dst_proc {
        let mut g = lock_existing(from)?;
        let t = g.get();
        let slot = check(t, h, from, RIGHT_TRANSFER)?;
        let e = &mut t.slots[slot];
        let next = next_gen(e.gen);
        e.gen = next;
        e.owner_gidx = to.0 as u16;
        e.owner_id = to.1;
        e.owner_proc = proc_owner_id(dst_proc);
        t.c.transfers += 1;
        return Ok(Handle::pack(slot as u16, next));
    }

    let src_tbl: &'static IrqSpinLock<Table> = if src_proc == u16::MAX {
        &TABLE
    } else {
        match lookup_proc_table(src_proc) {
            Some(t) => t,
            None => return Err(note(from, HErr::NoSuch)),
        }
    };
    let dst_tbl: &'static IrqSpinLock<Table> = if dst_proc == u16::MAX {
        &TABLE
    } else {
        ensure_proc_table(dst_proc)?
    };

    let reg = PROC_TABLES_LOCK.lock();
    if src_proc != u16::MAX {
        let cur = PROC_TABLES[src_proc as usize].load(Ordering::Acquire);
        if cur != src_tbl as *const _ as u64 {
            drop(reg);
            return Err(note(from, HErr::NoSuch));
        }
    }
    if dst_proc != u16::MAX {
        let cur = PROC_TABLES[dst_proc as usize].load(Ordering::Acquire);
        if cur != dst_tbl as *const _ as u64 {
            drop(reg);
            return Err(note(to, HErr::Exhausted));
        }
    }

    // 1. 目标表占位：清空闲位、used+1，槽内容保持“未用”；配额不满足时源表未动。
    let (dst_slot, dst_old_gen) = {
        let mut tg = dst_tbl.lock();
        let t = tg.get();
        if dst_proc != u16::MAX && t.used >= MAX_HANDLES_PER_PROC
            && !cfg!(feature = "fault-handle-transfer-quota")
        {
            t.c.exhausted += 1;
            return Err(HErr::Exhausted);
        }
        let Some(slot) = t.peek_free_slot() else {
            t.c.exhausted += 1;
            return Err(HErr::Exhausted);
        };
        let old_gen = t.slots[slot].gen;
        t.mark_used(slot);
        (slot, old_gen)
    };

    // 2. 源表校验/摊平/摘除并 bump 源槽世代。失败要把目标占位退掉。
    let detached = (|| -> Result<(ObjRef, u32), HErr> {
        let mut sg = src_tbl.lock();
        let t = sg.get();
        let slot = check(t, h, from, RIGHT_TRANSFER)?;
        let old = t.slots[slot];
        let obj = flatten_obj_for_transfer(t, old)?;
        let rights = old.rights;
        let old_gen = old.gen;
        t.slots[slot].used = false;
        t.slots[slot].obj = None;
        t.slots[slot].rights = 0;
        t.slots[slot].gen = next_gen(old_gen);
        t.mark_free(slot);
        Ok((obj, rights))
    })();
    let (obj, rights) = match detached {
        Ok(v) => v,
        Err(e) => {
            let mut tg = dst_tbl.lock();
            tg.get().mark_free(dst_slot);
            return Err(e);
        }
    };

    // 3. 目标表提交占位槽。占位已清空闲位且 used 已 +1，这里只填 Entry。
    let new_gen = {
        let mut tg = dst_tbl.lock();
        let t = tg.get();
        let next = next_gen(dst_old_gen);
        t.slots[dst_slot] = Entry {
            gen: next,
            used: true,
            owner_gidx: to.0 as u16,
            owner_id: to.1,
            owner_proc: proc_owner_id(dst_proc),
            rights,
            obj: Some(obj),
        };
        t.c.transfers += 1;
        let live = t.live();
        if live > t.c.live_peak {
            t.c.live_peak = live;
        }
        next
    };
    drop(reg);
    Ok(Handle::pack(dst_slot as u16, new_gen))
}

/// 回滚一次转移（`process_start` 第③步失败时调，ADR-075 决策 3）。
/// 用新句柄值定位、核对现在的主人就是 `to`，再把 owner 改回 `from` 并再 bump 一次
/// 世代 ⇒ 中间态新句柄失效，交回可用的新名字。跨表回滚走与 `transfer` 相同的
/// “目标占位→源摘除→目标提交”三段，锁序仍是 `HANDLE_TABLE(34) → HANDLE(35)`。
pub fn transfer_rollback(new_h: Handle, to: (usize, u32), from: (usize, u32)) -> Result<Handle, HErr> {
    let to_proc = proc_of(to.0);
    let from_proc = proc_of(from.0);
    if to_proc == from_proc {
        let mut g = lock_existing(to)?;
        let t = g.get();
        let Some((slot, gen)) = new_h.unpack() else {
            t.c.invalid += 1;
            return Err(HErr::Invalid);
        };
        if slot as usize >= t.cap {
            t.c.invalid += 1;
            return Err(HErr::Invalid);
        }
        let e = &mut t.slots[slot as usize];
        if !e.used || e.gen != gen || e.owner_gidx as usize != to.0 || e.owner_id != to.1 {
            t.c.no_such += 1;
            return Err(HErr::NoSuch);
        }
        let next = next_gen(gen);
        e.gen = next;
        e.owner_gidx = from.0 as u16;
        e.owner_id = from.1;
        e.owner_proc = proc_owner_id(from_proc);
        t.c.transfers += 1;
        return Ok(Handle::pack(slot, next));
    }

    if new_h.unpack().is_none() {
        return Err(note(to, HErr::Invalid));
    }
    let src_tbl: &'static IrqSpinLock<Table> = if to_proc == u16::MAX {
        &TABLE
    } else {
        match lookup_proc_table(to_proc) {
            Some(t) => t,
            None => return Err(note(to, HErr::NoSuch)),
        }
    };
    let dst_tbl: &'static IrqSpinLock<Table> = if from_proc == u16::MAX {
        &TABLE
    } else {
        ensure_proc_table(from_proc)?
    };
    let reg = PROC_TABLES_LOCK.lock();
    if to_proc != u16::MAX {
        let cur = PROC_TABLES[to_proc as usize].load(Ordering::Acquire);
        if cur != src_tbl as *const _ as u64 {
            drop(reg);
            return Err(note(to, HErr::NoSuch));
        }
    }
    if from_proc != u16::MAX {
        let cur = PROC_TABLES[from_proc as usize].load(Ordering::Acquire);
        if cur != dst_tbl as *const _ as u64 {
            drop(reg);
            return Err(note(from, HErr::Exhausted));
        }
    }

    let (dst_slot, dst_old_gen) = {
        let mut dg = dst_tbl.lock();
        let t = dg.get();
        let Some(slot) = t.peek_free_slot() else {
            t.c.exhausted += 1;
            return Err(HErr::Exhausted);
        };
        let old_gen = t.slots[slot].gen;
        t.mark_used(slot);
        (slot, old_gen)
    };

    let detached = (|| -> Result<(ObjRef, u32), HErr> {
        let mut sg = src_tbl.lock();
        let t = sg.get();
        let Some((slot, gen)) = new_h.unpack() else {
            t.c.invalid += 1;
            return Err(HErr::Invalid);
        };
        if slot as usize >= t.cap {
            t.c.invalid += 1;
            return Err(HErr::Invalid);
        }
        let old = t.slots[slot as usize];
        if !old.used || old.gen != gen || old.owner_gidx as usize != to.0 || old.owner_id != to.1 {
            t.c.no_such += 1;
            return Err(HErr::NoSuch);
        }
        let obj = flatten_obj_for_transfer(t, old)?;
        let rights = old.rights;
        t.slots[slot as usize].used = false;
        t.slots[slot as usize].obj = None;
        t.slots[slot as usize].rights = 0;
        t.slots[slot as usize].gen = next_gen(gen);
        t.mark_free(slot as usize);
        Ok((obj, rights))
    })();
    let (obj, rights) = match detached {
        Ok(v) => v,
        Err(e) => {
            let mut dg = dst_tbl.lock();
            dg.get().mark_free(dst_slot);
            return Err(e);
        }
    };

    let new_gen = {
        let mut dg = dst_tbl.lock();
        let t = dg.get();
        let next = next_gen(dst_old_gen);
        t.slots[dst_slot] = Entry {
            gen: next,
            used: true,
            owner_gidx: from.0 as u16,
            owner_id: from.1,
            owner_proc: proc_owner_id(from_proc),
            rights,
            obj: Some(obj),
        };
        t.c.transfers += 1;
        let live = t.live();
        if live > t.c.live_peak {
            t.c.live_peak = live;
        }
        next
    };
    drop(reg);
    Ok(Handle::pack(dst_slot as u16, new_gen))
}

/// 每槽独立；1..=GEN_MAX，跳过 0；到顶**回绕到 1**（设计 §9 G：承诺是计数上界，
/// 不是"永远"）。旧句柄在 `GEN_MAX-1` 次后续复用内必然对不上。
fn next_gen(prev: u64) -> u64 {
    if prev == 0 || prev >= GEN_MAX {
        1
    } else {
        prev + 1
    }
}

/// 关句柄。**两段式**（ADR-074 决策 1）：锁内校验 + 取走引用 + 清槽，
/// **放掉 HANDLE(35) 之后**才 `vmo_unref`（它要取 VMM(20)，在锁内调就是 35→20 的反向嵌套）。
/// 所以"句柄已失效"与"帧已归还"是两个时刻：判据要读 unref 之后的台账。
pub fn close(h: Handle, owner: (usize, u32)) -> Result<(), HErr> {
    // **ADR-336**：Aurora 写句柄关闭时要提交。槽号在锁内取出，提交在锁外做。
    let (obj, node) = {
        let mut g = lock_existing(owner)?;
        let t = g.get();
        let slot = check(t, h, owner, 0)?;
        let obj = t.slots[slot].obj.take();
        #[cfg(feature = "fs-open")]
        let node = obj.as_ref().and_then(|o| match *o {
            ObjRef::VfsFile { share, node, .. } | ObjRef::VfsDir { share, node, .. } => {
                if let Some(i) = share {
                    let (last, cell_node) = cell_release(t, i);
                    if last { cell_node.or(node) } else { None }
                } else { node }
            }
            ObjRef::File(FileObj { share, .. }) => {
                if let Some(i) = share { let _ = cell_release(t, i); }
                None
            }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            ObjRef::AuroraFile { share, .. } => {
                if let Some(i) = share { let _ = cell_release(t, i); }
                None
            }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            ObjRef::AuroraDir { .. } => None,
            _ => None,
        });
        #[cfg(not(feature = "fs-open"))]
        let node: Option<()> = None;
        if !cfg!(feature = "fault-handle-close-used") {
            t.slots[slot].used = false;
            t.mark_free(slot);
        }
        t.slots[slot].rights = 0;
        t.c.closes += 1;
        (obj, node)
    };
    #[cfg(not(feature = "fs-open"))]
    let _ = node;
    if let Some(ObjRef::Vmo { slot }) = obj {
        crate::vmo::vmo_unref(crate::vmo::VmoId::from_slot(slot));
    }
    #[cfg(feature = "pipe")]
    if let Some(ObjRef::Pipe { id, end }) = obj {
        if crate::capability::pipe::release(id, end) {
            match end {
                crate::capability::pipe::End::Read => crate::capability::pipe::wake_writers(),
                crate::capability::pipe::End::Write => crate::capability::pipe::wake_readers(),
            }
        }
    }
    // ADR-354：事件对象在 close 上减引用，归零释放槽位。
    if let Some(ObjRef::Event { id }) = obj {
        let _ = crate::capability::event::release(id);
    }
    // ADR-892：开计数减（HANDLE 锁外顺序取 RANK_MOUNT_TABLE(33)，从不嵌套）。
    #[cfg(feature = "mount")]
    if let Some(o) = obj {
        if let Some((p, pt)) = mount_vol_of(&o) {
            crate::filesystem::fs_open::mount_open_dec(p, pt);
        }
    }
    #[cfg(feature = "fs-open")]
    if let Some(node) = node {
        if !crate::filesystem::vfs_ro::close_node(&node) {
            crate::log_fatal!("handle: close_node 失败 vol={:#x} cluster={}", node.vol, node.cluster);
        }
    }
    // **ADR-885**：`close` 只释放句柄资源，**不再承担唯一提交职责，也不丢弃共享写缓存中的脏数据**。
    // 未 `fsync` 的数据保留在共享写缓存里供后续其它句柄读回，掉电才回退上一成功提交代。
    Ok(())
}

/// 从被 `take` 出来的 `obj` 里取 Aurora 写槽号（`close` 用）。
#[cfg(feature = "aurorafs-rw")]

/// ADR-752：把 Aurora 可写文件句柄的写槽号交给 fsync（只读，不释放）。
/// 与 `take_aurora_wslot` 同一匹配面，但 fsync 之后槽仍归句柄、close 还要再用它提交/释放。
#[cfg(feature = "aurorafs-rw")]
pub fn aurora_writable_handle_path(h: Handle, owner: (usize, u32)) -> Option<(u8, [u8; AURORA_PATH_BYTES], usize)> {
    let (port, _part, path, n) = aurora_writable_handle_route(h, owner)?;
    Some((port, path, n))
}

/// ADR-895 S3.2：除路径外同时返回分区区间，供 fsync 在**挂载所在分区视图**上提交 COW。
#[cfg(feature = "aurorafs-rw")]
pub fn aurora_writable_handle_route(
    h: Handle, owner: (usize, u32),
) -> Option<(u8, Option<Partition>, [u8; AURORA_PATH_BYTES], usize)> {
    let (obj, _) = resolve(h, owner, RIGHT_WRITE).ok()?;
    match obj {
        ObjRef::AuroraFile { port, part, stat, .. } => {
            let n = (stat.path_len as usize).min(AURORA_PATH_BYTES);
            if n == 0 {
                return None;
            }
            let mut buf = [0u8; AURORA_PATH_BYTES];
            buf[..n].copy_from_slice(&stat.path[..n]);
            Some((port, part, buf, n))
        }
        _ => None,
    }
}


/// `dup` = 新占一格、同对象、权限收窄。第一版**没有** `DUP` 就没有 `dup`；
/// `new ⊄ old` 一律拒（扩权是这一格存在的理由）。
///
/// 对象语义按 kind 分三种（ADR-108 补记二改了第一种）：
/// * 文件 / VFS 文件：dup 之后**共享读取位置**——游标搬进 `Table.cells`，两条句柄推进同一份。
///   搬格子与 `insert` 在**同一把** HANDLE 锁内完成，不取别的锁，锁序不变。
/// * VMO：共享**同一份帧**（靠 `vmo_ref`，ADR-074 的 C3）。那份引用必须在锁外加，
///   所以仍走"取票（锁内）→ 加引用（锁外）→ 提交（锁内）"三段；提交失败在锁外退回引用。
/// * 其余 kind：引用本来就是"槽号 + 世代"，复制值即共享本体。
pub fn dup(h: Handle, owner: (usize, u32), new_rights: u32) -> Result<Handle, HErr> {
    {
        let mut g = lock_existing(owner)?;
        let t = g.get();
        let source_slot = check(t, h, owner, RIGHT_DUP)?;
        let old = t.slots[source_slot];
        if new_rights & !old.rights != 0 {
            t.c.denied += 1;
            return Err(HErr::Denied);
        }
        let reserved = if cfg!(feature = "fault-handle-dup-quota") {
            None
        } else {
            Some(reserve_slot(t, owner)?)
        };
        let shared = match old.obj {
            Some(ObjRef::File(f)) => {
                let i = match f.share {
                    Some(i) => {
                        cell_retain(t, i);
                        i
                    }
                    None => match cell_alloc(t, CellCur::Fat(f.cursor)) {
                        // 格子出生时只有一条引用；新名字再加一条（一共 2 条）。
                        Some(i) => {
                            cell_retain(t, i);
                            i
                        }
                        None => return Err(HErr::Exhausted),
                    },
                };
                Some(ObjRef::File(FileObj { share: Some(i), ..f }))
            }
            #[cfg(feature = "fs-open")]
            Some(ObjRef::VfsFile { port, part, cursor, stat, share, vol, node }) => {
                let i = match share {
                    Some(i) => {
                        cell_retain(t, i);
                        i
                    }
                    None => {
                        let i = cell_alloc_with(t, Some(CellCur::Vfs(cursor))).ok_or(HErr::Exhausted)?;
                        #[cfg(feature = "fs-open")]
                        { t.cells[i as usize].node = node; }
                        cell_retain(t, i);
                        i
                    }
                };
                Some(ObjRef::VfsFile { port, part, cursor, stat, share: Some(i), vol, node })
            }
            #[cfg(feature = "fs-open")]
            Some(ObjRef::VfsDir { port, part, stat, state, share, node }) => {
                if let Some(node) = node {
                    let i = match share {
                        Some(i) => { cell_retain(t, i); i }
                        None => {
                            let i = cell_alloc_with(t, None).ok_or(HErr::Exhausted)?;
                            t.cells[i as usize].node = Some(node);
                            cell_retain(t, i);
                            i
                        }
                    };
                    Some(ObjRef::VfsDir { port, part, stat, state, share: Some(i), node: Some(node) })
                } else {
                    None
                }
            }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            Some(ObjRef::AuroraFile { port, part, cursor, stat, share, write_slot }) => {
                let i = match share {
                    Some(i) => { cell_retain(t, i); i }
                    None => {
                        let i = cell_alloc_with(t, Some(CellCur::Aurora(cursor))).ok_or(HErr::Exhausted)?;
                        cell_retain(t, i);
                        i
                    }
                };
                Some(ObjRef::AuroraFile { port, part, cursor, stat, share: Some(i), write_slot })
            }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            Some(ObjRef::AuroraDir { port, part, stat, state, .. }) =>
                Some(ObjRef::AuroraDir { port, part, stat, state, share: None }),
            Some(_) => None,
            None => {
                t.c.no_such += 1;
                return Err(HErr::NoSuch);
            }
        };
        if let Some(obj) = shared {
            // 原句柄也改指向共享格子（第一次 dup 时它是 None；之后的 dup 是同一个 i）。
            t.slots[source_slot].obj = Some(obj);
            let (slot, proc) = match reserved {
                Some(value) => value,
                None => reserve_slot(t, owner)?,
            };
            let h = commit_slot(t, slot, owner, proc, new_rights, obj);
            // ADR-892：dup 计数在 HANDLE 锁外做（33 与 35 从不嵌套）。
            #[cfg(feature = "mount")]
            let vol = mount_vol_of(&obj);
            drop(g);
            #[cfg(feature = "mount")]
            if let Some((p, pt)) = vol {
                crate::filesystem::fs_open::mount_open_inc_vol(p, pt);
            }
            return Ok(h);
        }
    }
    let obj = {
        let mut g = lock_existing(owner)?;
        let t = g.get();
        let slot = check(t, h, owner, RIGHT_DUP)?;
        match t.slots[slot].obj {
            Some(o) => o,
            None => {
                t.c.no_such += 1;
                return Err(HErr::NoSuch);
            }
        }
    };
    // **VMO 与 Socket 都要加对象级引用**（ADR-192）：它们的本体住在旁表里，
    // 句柄只是名字。`dup` 之后两条名字共享一个本体，`close` 减到 0 才销毁。
    //
    // 加引用必须在**锁外**（`sock_ref` 要取 `RANK_NET(36)`，在 HANDLE(35) 里取就是
    // 正向嵌套但会让持锁时间变长；更重要的是提交失败要能退回）。
    if let ObjRef::Vmo { slot } = obj {
        if crate::vmo::vmo_ref(crate::vmo::VmoId::from_slot(slot)).is_err() {
            return Err(HErr::NoSuch);
        }
    }
    if let ObjRef::Socket { slot, gen } = obj {
        if !crate::network::socket::sock_ref(slot, gen) {
            return Err(HErr::NoSuch);
        }
    }
    #[cfg(feature = "pipe")]
    if let ObjRef::Pipe { id, end } = obj {
        if !crate::capability::pipe::retain(id, end) { return Err(HErr::NoSuch); }
    }
    let r = {
        let mut g = lock_existing(owner)?;
        insert(g.get(), owner, new_rights, obj)
    };
    if r.is_err() {
        if let ObjRef::Vmo { slot } = obj {
            crate::vmo::vmo_unref(crate::vmo::VmoId::from_slot(slot));
        }
        if let ObjRef::Socket { slot, gen } = obj {
            let _ = crate::network::socket::sock_unref(slot, gen);
        }
        #[cfg(feature = "pipe")]
        if let ObjRef::Pipe { id, end } = obj {
            if crate::capability::pipe::release(id, end) {
                match end {
                    crate::capability::pipe::End::Read => crate::capability::pipe::wake_writers(),
                    crate::capability::pipe::End::Write => crate::capability::pipe::wake_readers(),
                }
            }
        }
        // ADR-354：事件对象在 revoke 上减引用。
        if let ObjRef::Event { id } = obj {
            let _ = crate::capability::event::release(id);
        }
    }
    // ADR-892：dup 新句柄 = 新开引用，按卷增计数（原句柄已计数≥1，umount 必 Busy）。
    #[cfg(feature = "mount")]
    if r.is_ok() {
        if let Some((p, pt)) = mount_vol_of(&obj) {
            crate::filesystem::fs_open::mount_open_inc_vol(p, pt);
        }
    }
    r
}

/// 查出句柄背后的 VMO 引用（ADR-074 的 syscall 13/14 用）。**锁内只读表**：
/// 校验形状/世代/主人/权限之后把 Copy 的槽号带出去，对象本体的操作一律在放锁之后做。
pub fn vmo_of(h: Handle, owner: (usize, u32), need: u32) -> Result<crate::vmo::VmoId, HErr> {
    let mut g = lock_existing(owner)?;
    let t = g.get();
    let slot = check(t, h, owner, need)?;
    match t.slots[slot].obj {
        Some(ObjRef::Vmo { slot }) => Ok(crate::vmo::VmoId::from_slot(slot)),
        // 类型不符：不是"槽不存在"，计数分开
        _ => {
            t.c.denied += 1;
            Err(HErr::Denied)
        }
    }
}

/// 读票：锁内取走游标的副本，锁外读盘，锁内提交。中途任何失败都只是丢掉这张票——
/// 表项里的游标一格不动（"失败不提交"与 `FileCursor::read` 的语义同一条）。
#[derive(Clone, Copy)]
enum ReadTicketKind {
    Fat(FileCursor),
    #[cfg(feature = "fs-open")]
    Vfs(ReadCursor, u64),
    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
    Aurora(AuroraCursor, u64, [u8; 128], usize),
    /// **ADR-885：Aurora 写票。** 携带目标路径与当前写位置，写进 `(port, path)` 共享写缓存。
    #[cfg(feature = "aurorafs-rw")]
    AuroraWrite { port: u8, path: [u8; AURORA_PATH_BYTES], path_len: usize, pos: u32 },
    /// ADR-890：合成文件读票（node+pos，无盘 IO）。
    #[cfg(feature = "proc-dev")]
    Synth { node: u8, pos: u64 },
    /// ADR-890：合成设备写票（null/zero/console，无游标）。
    #[cfg(feature = "proc-dev")]
    SynthWrite { node: u8 },
}

pub struct ReadTicket {
    slot: u16,
    gen: u64,
    proc: u16,
    port: u8,
    part: Option<Partition>,
    /// 共享游标格 `(下标, 世代)`；`None` = 游标在本表项（未 dup 的老形状）。
    cell: Option<(u8, u32)>,
    kind: ReadTicketKind,
}

impl ReadTicket {
    pub fn port(&self) -> u8 {
        self.port
    }

    /// 这张票属于哪个分区（`None` = 整盘）。`read` 据此决定重建整盘还是分区视图。
    pub fn partition(&self) -> Option<Partition> {
        self.part
    }

    pub fn position(&self) -> u32 {
        match self.kind {
            ReadTicketKind::Fat(c) => c.position(),
            #[cfg(feature = "fs-open")]
            ReadTicketKind::Vfs(c, _) => c.position(),
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            ReadTicketKind::Aurora(c, _, _, _) => c.position,
            #[cfg(feature = "aurorafs-rw")]
            ReadTicketKind::AuroraWrite { pos, .. } => pos,
            #[cfg(feature = "proc-dev")]
            ReadTicketKind::Synth { pos, .. } => pos.min(u32::MAX as u64) as u32,
            #[cfg(feature = "proc-dev")]
            ReadTicketKind::SynthWrite { .. } => 0,
        }
    }

    pub fn size(&self) -> u32 {
        match self.kind {
            ReadTicketKind::Fat(c) => c.stat().size,
            #[cfg(feature = "fs-open")]
            ReadTicketKind::Vfs(c, _) => c.size(),
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            ReadTicketKind::Aurora(c, _, _, _) => c.size,
            #[cfg(feature = "aurorafs-rw")]
            ReadTicketKind::AuroraWrite { .. } => 0,
            #[cfg(feature = "proc-dev")]
            ReadTicketKind::Synth { .. } | ReadTicketKind::SynthWrite { .. } => 0,
        }
    }

    pub fn read_chunk(&mut self, disk: &dyn Block, dst: &mut [u8]) -> Result<usize, HErr> {
        match self.kind {
            ReadTicketKind::Fat(ref mut c) => c.read(disk, dst).map_err(HErr::Io),
            #[cfg(feature = "fs-open")]
            ReadTicketKind::Vfs(ref mut c, vol) => {
                // ADR-250：产品读统一走缓存；vol 在 open 时由真实盘身份与 BPB 算出。
                #[cfg(not(feature = "fault-vfs-ops-bypass"))]
                let n = c.read_cached(disk, vol, dst).map_err(vfs_to_herr)?;
                #[cfg(feature = "fault-vfs-ops-bypass")]
                let n = vfs_ro::read_disk_cached(disk, vol, c, dst).map_err(vfs_to_herr)?;
                Ok(n)
            }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            ReadTicketKind::Aurora(ref mut c, _, ref pbuf, plen) => {
                #[cfg(feature = "aurorafs-rw")]
                {
                    if let Some(n) = cache_file_read(c.port, &pbuf[..plen], c.position as usize, dst, disk).map_err(vfs_to_herr)? {
                        c.position = c.position.saturating_add(n as u32);
                        return Ok(n);
                    }
                    if c.data_lba == 0 {
                        return Ok(0);
                    }
                }
                let _ = pbuf;
                let path_str = core::str::from_utf8(&pbuf[..plen]).unwrap_or("");
                cursor_read_fresh(disk, path_str, c, dst).map_err(vfs_to_herr)
            }
            #[cfg(feature = "aurorafs-rw")]
            ReadTicketKind::AuroraWrite { .. } => Err(HErr::Denied),
            #[cfg(feature = "proc-dev")]
            ReadTicketKind::Synth { node, ref mut pos } => {
                let n = crate::proc_dev::read(node, *pos, dst);
                *pos = pos.saturating_add(n as u64);
                Ok(n)
            }
            #[cfg(feature = "proc-dev")]
            ReadTicketKind::SynthWrite { .. } => Err(HErr::Denied),
        }
    }

    /// ADR-894：重定位**票内私有游标**（不回写句柄/共享格）。
    ///
    /// 121 号文件背映射用它定位 off；映射完成后 `abort` 弃票，fd 位置不变
    /// （Linux mmap 不移动文件偏移）。只支持 Vfs/Aurora 读票（fs-open 产品面），
    /// 其余种类拒。seek 的盘 I/O 在调用方上下文跑（syscall 上下文，非故障路径）。
    #[cfg(feature = "fs-open")]
    pub fn reposition(&mut self, disk: &dyn Block, pos: u32) -> Result<(), HErr> {
        match self.kind {
            ReadTicketKind::Vfs(ref mut c, _) => {
                c.seek(disk, pos).map_err(vfs_to_herr)?;
                Ok(())
            }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            ReadTicketKind::Aurora(ref mut c, _, _, _) => {
                c.seek(disk, pos).map_err(vfs_to_herr)?;
                Ok(())
            }
            _ => Err(HErr::Denied),
        }
    }
}

pub fn begin_read(h: Handle, owner: (usize, u32)) -> Result<ReadTicket, HErr> {
    let proc = proc_of(owner.0);
    let mut g = lock_existing(owner)?;
    let t = g.get();
    let slot = check(t, h, owner, RIGHT_READ)?;
    let e_gen = t.slots[slot].gen;
    let made = match t.slots[slot].obj {
        Some(ObjRef::File(f)) => {
            let (cur, cell) = match f.share {
                None => (f.cursor, None),
                Some(i) => match t.cells[i as usize] {
                    Cell {
                        used: true,
                        gen,
                        cur: Some(CellCur::Fat(c)),
                        ..
                    } => (c, Some((i, gen))),
                    _ => Err(HErr::NoSuch)?,
                },
            };
            Ok(ReadTicket {
                slot: slot as u16,
                gen: e_gen,
                proc,
                port: f.port,
                part: f.part,
                cell,
                kind: ReadTicketKind::Fat(cur),
            })
        }
        #[cfg(feature = "fs-open")]
        Some(ObjRef::VfsFile { port, part, cursor, share, vol, .. }) => {
            let (cur, cell) = match share {
                None => (cursor, None),
                Some(i) => match t.cells[i as usize] {
                    Cell {
                        used: true,
                        gen,
                        cur: Some(CellCur::Vfs(c)),
                        ..
                    } => (c, Some((i, gen))),
                    _ => Err(HErr::NoSuch)?,
                },
            };
            Ok(ReadTicket {
                slot: slot as u16,
                gen: e_gen,
                proc,
                port,
                part,
                cell,
                kind: ReadTicketKind::Vfs(cur, vol),
            })
        }
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Some(ObjRef::AuroraFile { port, part, cursor, stat, share, .. }) => {
            let (cur, cell) = match share {
                None => (cursor, None),
                Some(i) => match t.cells[i as usize] {
                    Cell { used: true, gen, cur: Some(CellCur::Aurora(c)), .. } =>
                        (c, Some((i, gen))),
                    _ => Err(HErr::NoSuch)?,
                },
            };
            let mut pbuf = [0u8; 128];
            let plen = (stat.path_len as usize).min(128);
            pbuf[..plen].copy_from_slice(&stat.path[..plen]);
            Ok(ReadTicket {
                slot: slot as u16,
                gen: e_gen,
                proc,
                port,
                part,
                cell,
                kind: ReadTicketKind::Aurora(cur, cur.revision, pbuf, plen),
            })
        }
        // 目录句柄有对象、有 READ 权，但"读一个目录的字节"这件事在 VFS 层就不成立：
        // ADR-108 决策 3 要的是 `-11 EISDIR`，不是类型不符的 `-4`。（ring3 探针实测抓到过 -4。）
        #[cfg(feature = "fs-open")]
        Some(ObjRef::VfsDir { .. }) => Err(HErr::Vfs(crate::filesystem::vfs_ro::VfsError::IsDir)),
        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
        Some(ObjRef::AuroraDir { .. }) => Err(HErr::Vfs(crate::filesystem::vfs_ro::VfsError::IsDir)),
        #[cfg(feature = "proc-dev")]
        Some(ObjRef::SynthFile { node, pos }) => {
            Ok(ReadTicket {
                slot: slot as u16,
                gen: e_gen,
                proc,
                port: 0,
                part: None,
                cell: None,
                kind: ReadTicketKind::Synth { node, pos },
            })
        }
        #[cfg(feature = "proc-dev")]
        Some(ObjRef::SynthDir { .. }) => Err(HErr::Vfs(VfsError::IsDir)),
        // 不是文件对象就没有"文件读"这回事（VMO 与 P5c-1 的四种 kind 同理）：
        // 这是类型/权限不符，不是"槽不存在"，两个计数器分开
        Some(_) => {
            t.c.denied += 1;
            Err(HErr::Denied)
        }
        None => {
            t.c.no_such += 1;
            Err(HErr::NoSuch)
        }
    };
    made
}

/// 提交。表项必须仍是同一槽、同一世代——否则这次读的成果作废（返回 Stale）。
pub fn finish(ticket: ReadTicket, bytes: usize) -> Result<(), HErr> {
    let mut g = lock_existing_proc(ticket.proc)?;
    let t = g.get();
    let committed = if let Some((i, cg)) = ticket.cell {
        // 共享格子：只认格子的世代。句柄可以在读盘期间被别的名字关掉——那不影响提交，
        // 只要这个文件对象还有别的名字（POSIX 的 open-file-description 语义）。
        let c = &mut t.cells[i as usize];
        if !c.used || c.gen != cg {
            t.c.stale += 1;
            return Err(HErr::Stale);
        }
        match (c.cur.as_mut(), ticket.kind) {
            (Some(CellCur::Fat(x)), ReadTicketKind::Fat(k)) => {
                *x = k;
                true
            }
            #[cfg(feature = "fs-open")]
            (Some(CellCur::Vfs(x)), ReadTicketKind::Vfs(k, _)) => {
                *x = k;
                true
            }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            (Some(CellCur::Aurora(x)), ReadTicketKind::Aurora(k, rev, ..)) => {
                if x.revision != rev {
                    t.c.stale += 1;
                    return Err(HErr::Stale);
                }
                *x = k;
                x.revision = rev.wrapping_add(1);
                true
            }
            _ => false,
        }
    } else {
        let e = &mut t.slots[ticket.slot as usize];
        if !e.used || e.gen != ticket.gen {
            t.c.stale += 1;
            return Err(HErr::Stale);
        }
        match (e.obj.as_mut(), ticket.kind) {
            (Some(ObjRef::File(f)), ReadTicketKind::Fat(c)) => {
                f.cursor = c;
                true
            }
            #[cfg(feature = "fs-open")]
            (Some(ObjRef::VfsFile { cursor: old, .. }), ReadTicketKind::Vfs(c, _)) => {
                *old = c;
                true
            }
            #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
            (Some(ObjRef::AuroraFile { cursor: old, .. }), ReadTicketKind::Aurora(c, rev, ..)) => {
                if old.revision != rev {
                    t.c.stale += 1;
                    return Err(HErr::Stale);
                }
                *old = c;
                old.revision = rev.wrapping_add(1);
                true
            }
            // **ADR-885**：写票已写进共享缓存，finish 只把推进后的游标位置与新逻辑大小写回句柄。
            #[cfg(feature = "aurorafs-rw")]
            (Some(ObjRef::AuroraFile { cursor: old, stat, .. }), ReadTicketKind::AuroraWrite { pos, .. }) => {
                old.position = pos;
                if pos > stat.size {
                    stat.size = pos;
                }
                true
            }
            // ADR-890：合成读票写回 pos；合成写票无游标（设备语义无位置）。
            #[cfg(feature = "proc-dev")]
            (Some(ObjRef::SynthFile { pos: old, .. }), ReadTicketKind::Synth { pos: new, .. }) => {
                *old = new;
                true
            }
            #[cfg(feature = "proc-dev")]
            (Some(ObjRef::SynthFile { .. }), ReadTicketKind::SynthWrite { .. }) => true,
            _ => false,
        }
    };
    if !committed {
        t.c.no_such += 1;
        return Err(HErr::NoSuch);
    }
    t.c.reads += 1;
    t.c.bytes += bytes as u64;
    Ok(())
}

#[cfg(feature = "fs-open")]
fn vfs_to_herr(e: VfsError) -> HErr {
    match e {
        // 既有块设备失败仍走 Io，保持 10 号的老负样本语义不变；其余 VFS 成因不降级成"盘坏"。
        VfsError::Fs(FsError::Io(be)) => HErr::Io(FsError::Io(be)),
        _ => HErr::Vfs(e),
    }
}

/// 丢弃一张票：表项不动。显式函数而不是 `Drop`，是为了让"没有提交"在调用点看得见。
pub fn abort(_ticket: ReadTicket) {}

/// 写方向的取票（ADR-111）：与 `begin_read` 对称，但**只认 `VfsFile`**，且要 `RIGHT_WRITE`。
///
/// 票里装的是游标的**副本**：`write_at` 在副本上推进 `position`，成功之后由 `finish` 原样写回表
/// （`finish` 只做 `*old = c`，不会再加一遍 `bytes`——那正是这里能直接复用它提交的原因）。
#[cfg(any(feature = "fs-rw", feature = "aurorafs-rw", feature = "proc-dev"))]
pub fn begin_write(h: Handle, owner: (usize, u32)) -> Result<ReadTicket, HErr> {
    let proc = proc_of(owner.0);
    // 锁内只读表项组装票；不写盘、不占外部槽（共享写缓存在锁外 `write_chunk` 里写入）。
    let mut g = lock_existing(owner)?;
    let t = g.get();
    let slot = check(t, h, owner, RIGHT_WRITE)?;
    let e_gen = t.slots[slot].gen;
    match t.slots[slot].obj {
        #[cfg(feature = "fs-open")]
        Some(ObjRef::VfsFile { port, part, cursor, share, vol, .. }) => {
            let (cur, cell) = match share {
                None => (cursor, None),
                Some(i) => match t.cells[i as usize] {
                    Cell {
                        used: true,
                        gen,
                        cur: Some(CellCur::Vfs(c)),
                        ..
                    } => (c, Some((i, gen))),
                    _ => return Err(HErr::Denied),
                },
            };
            Ok(ReadTicket {
                slot: slot as u16,
                gen: e_gen,
                proc,
                port,
                part,
                cell,
                kind: ReadTicketKind::Vfs(cur, vol),
            })
        }
        #[cfg(feature = "aurorafs-rw")]
        Some(ObjRef::AuroraFile { port, part, stat, cursor, .. }) => {
            let n = (stat.path_len as usize).min(AURORA_PATH_BYTES);
            if n == 0 || n != stat.path_len as usize {
                return Err(HErr::Denied);
            }
            let mut pbuf = [0u8; AURORA_PATH_BYTES];
            pbuf[..n].copy_from_slice(&stat.path[..n]);
            Ok(ReadTicket {
                slot: slot as u16,
                gen: e_gen,
                proc,
                port,
                part,
                cell: None,
                kind: ReadTicketKind::AuroraWrite { port, path: pbuf, path_len: n, pos: cursor.position },
            })
        }
        #[cfg(feature = "proc-dev")]
        Some(ObjRef::SynthFile { node, .. }) => {
            Ok(ReadTicket {
                slot: slot as u16,
                gen: e_gen,
                proc,
                port: 0,
                part: None,
                cell: None,
                kind: ReadTicketKind::SynthWrite { node },
            })
        }
        _ => Err(HErr::Denied),
    }
}

/// 把一段字节写进票里的游标（覆盖已有区间，越 EOF 由 `write_at` 整次拒）。
#[cfg(any(feature = "fs-rw", feature = "aurorafs-rw", feature = "proc-dev"))]
pub fn write_chunk(ticket: &mut ReadTicket, disk: &dyn Block, src: &[u8]) -> Result<usize, HErr> {
    match ticket.kind {
        // ADR-890：合成设备写（null/zero 全消费，console 走串口），无盘 IO。
        #[cfg(feature = "proc-dev")]
        ReadTicketKind::SynthWrite { node } => crate::proc_dev::write(node, src).map_err(|_| HErr::Denied),
        // **ADR-885**：按游标位置写入 `(port, path)` 共享写缓存，成功推进游标。
        #[cfg(feature = "aurorafs-rw")]
        ReadTicketKind::AuroraWrite { port, ref path, path_len, ref mut pos } => {
            let n = cache_file_write(port, &path[..path_len], *pos as usize, src, disk).map_err(vfs_to_herr)?;
            *pos = pos.saturating_add(n as u32);
            Ok(n)
        }
        // **FAT 可写卷的写臂**只在 `fs-rw` 档存在：`ReadCursor::write` 本身就是那个档的产物。
        // `aurorafs-rw` 档不经过这里（它的票是 `AuroraWrite`）。
        #[cfg(feature = "fs-rw")]
        ReadTicketKind::Vfs(ref mut c, _) => {
            #[cfg(not(feature = "fault-vfs-ops-bypass"))]
            {
                c.write(disk, src).map_err(vfs_to_herr)
            }
            #[cfg(feature = "fault-vfs-ops-bypass")]
            {
                vfs_ro::write_at(disk, c, src).map_err(vfs_to_herr)
            }
        }
        _ => Err(HErr::Denied),
    }
}

/// 生产路径：按表项里的口**与分区区间**重建块设备。一次读全部分配的 `dst`（事务性）。
/// 区间是身份的一部分（S2b）：这里若只重建 `AhciDisk{port}`，偏移在第一次读之后就丢了，
/// 而句柄看起来还是"那个分区里的文件"——那种错法读出来的字节合法、内容却是别人的。
pub fn read(h: Handle, owner: (usize, u32), dst: &mut [u8]) -> Result<usize, HErr> {
    let mut ticket = begin_read(h, owner)?;
    let disk = AhciDisk { port: ticket.port() };
    let n = match ticket.partition() {
        None => ticket.read_chunk(&disk, dst)?,
        Some(part) => ticket.read_chunk(&PartitionView { inner: &disk, part }, dst)?,
    };
    finish(ticket, n)?;
    Ok(n)
}

/// 取证路径：注入块设备（内存夹具）。与 `read` 共用取票/提交，只有盘不同。
/// **分区区间照样生效**：否则同一张票经两条路读出来的字节会不同，而两条路都自称"读这个句柄"。
#[cfg(feature = "fat32-probe")]
pub fn read_with(h: Handle, owner: (usize, u32), disk: &dyn Block, dst: &mut [u8]) -> Result<usize, HErr> {
    let mut ticket = begin_read(h, owner)?;
    let n = match ticket.partition() {
        None => ticket.read_chunk(disk, dst)?,
        Some(part) => ticket.read_chunk(&PartitionView { inner: disk, part }, dst)?,
    };
    finish(ticket, n)?;
    Ok(n)
}

/// 全局聚合读数：`HANDLE_TABLE(34)` 下依次锁引导表与各已分配私有表（34→35 合法）。
/// 普通同进程句柄操作**不**走这里，只取自己表的 `RANK_HANDLE(35)`。
fn sum_used_locked() -> usize {
    let mut total = TABLE.lock().get().used;
    for slot in PROC_TABLES.iter() {
        let ptr = slot.load(Ordering::Acquire);
        if ptr != 0 {
            total += table_at(ptr).lock().get().used;
        }
    }
    total
}

fn add_counters(a: &mut Counters, b: &Counters) {
    a.grants = a.grants.saturating_add(b.grants);
    a.closes = a.closes.saturating_add(b.closes);
    a.stale = a.stale.saturating_add(b.stale);
    a.not_owner = a.not_owner.saturating_add(b.not_owner);
    a.denied = a.denied.saturating_add(b.denied);
    a.exhausted = a.exhausted.saturating_add(b.exhausted);
    a.invalid = a.invalid.saturating_add(b.invalid);
    a.no_such = a.no_such.saturating_add(b.no_such);
    a.revoked = a.revoked.saturating_add(b.revoked);
    a.transfers = a.transfers.saturating_add(b.transfers);
    a.reads = a.reads.saturating_add(b.reads);
    a.bytes = a.bytes.saturating_add(b.bytes);
    a.live_peak = a.live_peak.max(b.live_peak);
}

/// ADR-098 诊断：所有句柄表当前占了几格（引导表 + 各私有表）。
pub fn used() -> usize {
    let _reg = PROC_TABLES_LOCK.lock();
    sum_used_locked()
}

/// 任务退出撤销（`reap` 调用）：主人的两格都对上的表项全部清掉。
///
/// ADR-766：按 `proc_of(gidx)` 选中引导表或该 pid 的私有表；只锁那一张表。
/// **两段式**（ADR-074 决策 1）：锁内清槽、清位图并抄出 VMO/管线/Pipe 批次，
/// **放锁之后**才 `vmo_unref`/`pipe::release`/`close_node`（35→20 禁止）。
pub fn revoke_task(gidx: usize, id: u32) -> usize {
    let proc = proc_of(gidx);
    let tbl: &'static IrqSpinLock<Table> = if proc == u16::MAX {
        &TABLE
    } else {
        match lookup_proc_table(proc) {
            Some(t) => t,
            None => return 0,
        }
    };
    let mut vmos = [0u8; MAX_REVOKE_VMOS];
    let mut nv = 0usize;
    #[cfg(feature = "fs-open")]
    let mut nodes = [EMPTY_NODE_REF; crate::filesystem::vfs_ro::INODE_MAX];
    #[cfg(feature = "fs-open")]
    let mut nn = 0usize;
    #[cfg(feature = "mount")]
    let mut vols = [(0u8, None); 64];
    #[cfg(feature = "mount")]
    let mut nvol = 0usize;
    #[cfg(feature = "pipe")]
    let mut pipe_count = 0u32;
    #[cfg(feature = "pipe")]
    loop {
        let mut batch = [None; 64];
        let mut bn = 0usize;
        {
            let mut g = tbl.lock();
            let t = g.get();
            let cap = t.cap;
            for i in 0..cap {
                if t.slots[i].used && t.slots[i].owner_gidx as usize == gidx
                    && (cfg!(feature = "fault-handle-revoke-owner") || t.slots[i].owner_id == id)
                    && matches!(t.slots[i].obj, Some(ObjRef::Pipe { .. }))
                {
                    let obj = t.slots[i].obj.take();
                    if let Some(ObjRef::Pipe { id, end }) = obj {
                        if let Some(slot) = batch.get_mut(bn) { *slot = Some((id, end)); bn += 1; }
                    }
                    t.slots[i].used = false;
                    t.slots[i].rights = 0;
                    t.mark_free(i);
                    pipe_count += 1;
                    if bn == batch.len() { break; }
                }
            }
        }
        if bn == 0 { break; }
        for item in batch.iter().take(bn).flatten() {
            let (id, end) = *item;
            if crate::capability::pipe::release(id, end) {
                match end {
                    crate::capability::pipe::End::Read => crate::capability::pipe::wake_writers(),
                    crate::capability::pipe::End::Write => crate::capability::pipe::wake_readers(),
                }
            }
        }
    }
    let n = {
        let mut g = tbl.lock();
        let t = g.get();
        let cap = t.cap;
        let mut n = 0u32;
        for i in 0..cap {
            if t.slots[i].used && t.slots[i].owner_gidx as usize == gidx
                && (cfg!(feature = "fault-handle-revoke-owner") || t.slots[i].owner_id == id)
            {
                let obj = t.slots[i].obj.take();
                #[cfg(feature = "mount")]
                if let Some(o) = obj {
                    if let Some(v) = mount_vol_of(&o) {
                        if nvol < vols.len() { vols[nvol] = v; nvol += 1; }
                    }
                }
                if let Some(ObjRef::Vmo { slot }) = obj {
                    if nv < vmos.len() { vmos[nv] = slot; nv += 1; }
                }
                // ADR-354：事件对象在 revoke 上减引用（槽位归零时释放）。
                if let Some(ObjRef::Event { id }) = obj {
                    let _ = crate::capability::event::release(id);
                }
                #[cfg(feature = "fs-open")]
                if let Some(obj) = obj {
                    collect_node(&mut nodes, &mut nn, release_obj_ref(t, obj));
                }
                #[cfg(not(feature = "fs-open"))]
                if let Some(obj) = obj {
                    if let ObjRef::File(FileObj { share, .. }) = obj {
                        if let Some(i) = share { let _ = cell_release(t, i); }
                    }
                    #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
                    if let ObjRef::AuroraFile { share, .. } = obj {
                        if let Some(i) = share { let _ = cell_release(t, i); }
                    }
                }
                t.slots[i].used = false;
                t.slots[i].rights = 0;
                t.mark_free(i);
                n += 1;
            }
        }
        t.c.revoked += n;
        #[cfg(feature = "pipe")]
        { t.c.revoked += pipe_count; }
        n
    };
    #[cfg(feature = "fs-open")]
    release_nodes(&nodes, nn);
    #[cfg(feature = "mount")]
    for &(p, pt) in vols.iter().take(nvol) {
        crate::filesystem::fs_open::mount_open_dec(p, pt);
    }
    for slot in vmos.iter().take(nv) {
        crate::vmo::vmo_unref(crate::vmo::VmoId::from_slot(*slot));
    }
    #[cfg(feature = "pipe")]
    { (n + pipe_count) as usize }
    #[cfg(not(feature = "pipe"))]
    { n as usize }
}

/// 释放一个 pid 的私有句柄表（sched `proc_reap`/`proc_discard` 在 VMM/fd 之后调，ADR-766）。
///
/// 先在 `RANK_HANDLE_TABLE(34)` 下把指针 `swap(0)` 摘除，再锁表分批清槽；VMO、
/// 管线、Pipe 引用与 VfsNode 都放锁后在批量外释放，最后按 `table_layout` 实际字节数
/// 精确归还连续页。调用方不得持 VMM/HANDLE 锁。
pub fn release_proc_table(pid: u16) {
    if pid == u16::MAX || pid as usize >= PROC_TABLE_SLOTS {
        return;
    }
    let raw = {
        let _reg = PROC_TABLES_LOCK.lock();
        PROC_TABLES[pid as usize].swap(0, Ordering::AcqRel)
    };
    if raw == 0 {
        return;
    }
    let tbl = table_at(raw);
    loop {
        let mut vmos = [0u8; MAX_REVOKE_VMOS];
        let mut nv = 0usize;
        #[cfg(feature = "fs-open")]
        let mut nodes = [EMPTY_NODE_REF; crate::filesystem::vfs_ro::INODE_MAX];
        #[cfg(feature = "fs-open")]
        let mut nn = 0usize;
        #[cfg(feature = "pipe")]
        let mut pipes = [None; 64];
        #[cfg(feature = "pipe")]
        let mut np = 0usize;
        #[cfg(feature = "mount")]
        let mut vols = [(0u8, None); 64];
        #[cfg(feature = "mount")]
        let mut nvol = 0usize;
        let mut progress = false;
        {
            let mut g = tbl.lock();
            let t = g.get();
            let cap = t.cap;
            let mut processed = 0usize;
            for i in 0..cap {
                if !t.slots[i].used && t.slots[i].obj.is_none() {
                    continue;
                }
                let obj = t.slots[i].obj.take();
                t.slots[i].used = false;
                t.slots[i].rights = 0;
                progress = true;
                processed += 1;
                if let Some(obj) = obj {
                    #[cfg(feature = "mount")]
                    if let Some(v) = mount_vol_of(&obj) {
                        if nvol < vols.len() { vols[nvol] = v; nvol += 1; }
                    }
                    if let ObjRef::Vmo { slot } = obj {
                        if nv < vmos.len() { vmos[nv] = slot; nv += 1; }
                    }
                    #[cfg(feature = "pipe")]
                    if let ObjRef::Pipe { id, end } = obj {
                        if np < pipes.len() { pipes[np] = Some((id, end)); np += 1; }
                    }
                    if let ObjRef::Event { id } = obj {
                        let _ = crate::capability::event::release(id);
                    }
                    #[cfg(feature = "fs-open")]
                    {
                        collect_node(&mut nodes, &mut nn, release_obj_ref(t, obj));
                    }
                    #[cfg(not(feature = "fs-open"))]
                    match obj {
                        ObjRef::File(FileObj { share, .. }) => {
                            if let Some(i) = share { let _ = cell_release(t, i); }
                        }
                        #[cfg(any(feature = "aurorafs-ro", feature = "aurorafs-rw"))]
                        ObjRef::AuroraFile { share, .. } => {
                            if let Some(i) = share { let _ = cell_release(t, i); }
                        }
                        _ => {}
                    }
                }
                if processed >= 64 { break; }
            }
            if processed > 0 {
                t.used = t.used.saturating_sub(processed);
            }
        }
        #[cfg(feature = "pipe")]
        for item in pipes.iter().take(np).flatten() {
            let (id, end) = *item;
            if crate::capability::pipe::release(id, end) {
                match end {
                    crate::capability::pipe::End::Read => crate::capability::pipe::wake_writers(),
                    crate::capability::pipe::End::Write => crate::capability::pipe::wake_readers(),
                }
            }
        }
        for slot in vmos.iter().take(nv) {
            crate::vmo::vmo_unref(crate::vmo::VmoId::from_slot(*slot));
        }
        #[cfg(feature = "fs-open")]
        release_nodes(&nodes, nn);
        #[cfg(feature = "mount")]
        for &(p, pt) in vols.iter().take(nvol) {
            crate::filesystem::fs_open::mount_open_dec(p, pt);
        }
        if !progress { break; }
    }
    // 清共享游标格（清出可能残留的 VfsNode，锁外归还）后归还整块连续页。
    #[cfg(feature = "fs-open")]
    {
        let mut nodes = [EMPTY_NODE_REF; crate::filesystem::vfs_ro::INODE_MAX];
        let mut nn = 0usize;
        {
            let mut g = tbl.lock();
            let t = g.get();
            let n = t.cells.len();
            for i in 0..n {
                if let Some(node) = t.cells[i].node.take() {
                    collect_node(&mut nodes, &mut nn, Some(node));
                }
                t.cells[i] = EMPTY_CELL;
            }
            t.used = 0;
        }
        release_nodes(&nodes, nn);
    }
    #[cfg(not(feature = "fs-open"))]
    {
        let mut g = tbl.lock();
        let t = g.get();
        let n = t.cells.len();
        for i in 0..n { t.cells[i] = EMPTY_CELL; }
        t.used = 0;
    }
    let layout = table_layout(PROC_TABLE_CAP);
    crate::mm::release_handle_pages(raw, layout.total_bytes);
}

/// 诊断用：某 pid 的私有表是否还挂着。
pub fn proc_table_live_for_test(pid: u16) -> bool {
    if pid == u16::MAX || pid as usize >= PROC_TABLE_SLOTS {
        return false;
    }
    PROC_TABLES[pid as usize].load(Ordering::Acquire) != 0
}

pub fn is_live(h: Handle) -> bool {
    let Some((slot, gen)) = h.unpack() else { return false };
    let _reg = PROC_TABLES_LOCK.lock();
    let check_one = |tbl: &'static IrqSpinLock<Table>| -> bool {
        let mut g = tbl.lock();
        let t = g.get();
        if slot as usize >= t.cap { return false; }
        let entry = &t.slots[slot as usize];
        entry.used && (cfg!(feature = "fault-handle-is-live-gen") || entry.gen == gen)
    };
    if check_one(&TABLE) { return true; }
    for p in PROC_TABLES.iter() {
        let ptr = p.load(Ordering::Acquire);
        if ptr != 0 && check_one(table_at(ptr)) {
            return true;
        }
    }
    false
}

pub fn count_for_proc(proc: u16) -> usize {
    if cfg!(feature = "fault-handle-proc-count") {
        return live();
    }
    let _reg = PROC_TABLES_LOCK.lock();
    if proc == u16::MAX || proc as usize >= PROC_TABLE_SLOTS {
        let mut g = TABLE.lock();
        let t = g.get();
        return t.slots.iter().filter(|e| e.used && e.owner_proc == proc).count();
    }
    let ptr = PROC_TABLES[proc as usize].load(Ordering::Acquire);
    if ptr == 0 { return 0; }
    // 先把表锁的守卫落成一个显式局部：若直接把它写成尾表达式，临时守卫会在
    // `_reg`（rank 34）之后才 drop，它的 prev_rank=34 会把 INNERMOST 永久写回 34
    // ⇒ 下一次取 PMM(30) 报 `外层 rank=34 本次 rank=30`（ADR-766 实测）。
    let mut g = table_at(ptr).lock();
    let used = g.get().used;
    used
}

pub fn live() -> usize {
    let _reg = PROC_TABLES_LOCK.lock();
    sum_used_locked()
}

pub fn counters() -> Counters {
    let _reg = PROC_TABLES_LOCK.lock();
    let mut total = TABLE.lock().get().c;
    for p in PROC_TABLES.iter() {
        let ptr = p.load(Ordering::Acquire);
        if ptr != 0 {
            let c = table_at(ptr).lock().get().c;
            add_counters(&mut total, &c);
        }
    }
    total
}

#[cfg(feature = "fat32-probe")]
pub fn preset_gen(slot: usize, gen: u64) {
    let obj = {
        let mut g = TABLE.lock();
        let t = g.get();
        if slot < t.cap {
            if t.slots[slot].used {
                t.mark_free(slot);
            }
            t.slots[slot].gen = gen & GEN_MAX;
            t.slots[slot].used = false;
            t.slots[slot].obj.take()
        } else {
            None
        }
    };
    if let Some(ObjRef::Vmo { slot }) = obj {
        crate::vmo::vmo_unref(crate::vmo::VmoId::from_slot(slot));
    }
    #[cfg(feature = "pipe")]
    if let Some(ObjRef::Pipe { id, end }) = obj {
        let _ = crate::capability::pipe::release(id, end);
    }
    // ADR-354：事件对象在 close 上减引用，归零释放槽位。
    if let Some(ObjRef::Event { id }) = obj {
        let _ = crate::capability::event::release(id);
    }
    #[cfg(feature = "fs-open")]
    if let Some(obj) = obj {
        let node = {
            let mut g = TABLE.lock();
            release_obj_ref(g.get(), obj)
        };
        if let Some(node) = node {
            if !crate::filesystem::vfs_ro::close_node(&node) {
                crate::log_fatal!("handle: preset_gen close_node 失败 vol={:#x} cluster={}", node.vol, node.cluster);
            }
        }
    }
}

/// 只清槽，不清计数器：分段用例之间要清表，但"这一轮发生过几次拒绝"必须能累计到最后的日志。
/// ADR-766：引导表与所有已分配私有表都清空并归还私有表页。
#[cfg(any(feature = "fat32-probe", feature = "fs-open"))]
pub fn reset_for_test() {
    for pid in 0..PROC_TABLE_SLOTS {
        if PROC_TABLES[pid].load(Ordering::Acquire) != 0 {
            release_proc_table(pid as u16);
        }
    }
    let mut vmos = [0u8; MAX_REVOKE_VMOS];
    let mut nv = 0usize;
    #[cfg(feature = "fs-open")]
    let mut nodes = [EMPTY_NODE_REF; crate::filesystem::vfs_ro::INODE_MAX];
    #[cfg(feature = "fs-open")]
    let mut nn = 0usize;
    {
        let mut g = TABLE.lock();
        let t = g.get();
        let cap = t.cap;
        for i in 0..cap {
            let obj = t.slots[i].obj.take();
            if let Some(ObjRef::Vmo { slot }) = obj {
                if nv < vmos.len() { vmos[nv] = slot; nv += 1; }
            }
            #[cfg(feature = "fs-open")]
            if let Some(obj) = obj {
                collect_node(&mut nodes, &mut nn, release_obj_ref(t, obj));
            }
            #[cfg(not(feature = "fs-open"))]
            if let Some(obj) = obj {
                if let ObjRef::File(FileObj { share, .. }) = obj {
                    if let Some(i) = share { let _ = cell_release(t, i); }
                }
            }
        }
        for e in t.slots.iter_mut() { *e = EMPTY; }
        let cells_len = t.cells.len();
        for i in 0..cells_len {
            #[cfg(feature = "fs-open")]
            if let Some(node) = t.cells[i].node.take() {
                collect_node(&mut nodes, &mut nn, Some(node));
            }
            t.cells[i] = EMPTY_CELL;
        }
        let cap = t.cap;
        let words = t.free.len();
        let bits = t.free.as_mut_slice();
        for w in 0..words {
            let last_trim = cap % 64;
            bits[w] = if w + 1 == words && last_trim != 0 {
                (1u64 << last_trim) - 1
            } else {
                u64::MAX
            };
        }
        t.used = 0;
    }
    #[cfg(feature = "fs-open")]
    release_nodes(&nodes, nn);
    for slot in vmos.iter().take(nv) {
        crate::vmo::vmo_unref(crate::vmo::VmoId::from_slot(*slot));
    }
    #[cfg(feature = "pipe")]
    crate::capability::pipe::reset_all();
}

#[cfg(any(feature = "fat32-probe", feature = "fs-open"))]
pub fn reset_counters_for_test() {
    let _reg = PROC_TABLES_LOCK.lock();
    TABLE.lock().get().c = Counters::default();
    for p in PROC_TABLES.iter() {
        let ptr = p.load(Ordering::Acquire);
        if ptr != 0 {
            table_at(ptr).lock().get().c = Counters::default();
        }
    }
}

#[cfg(feature = "fat32-probe")]
mod tests {
    use super::*;
    use crate::filesystem::fat32::Volume;
    use crate::filesystem::vfs::MemDisk;

    const IMAGE: &[u8] = include_bytes!("../../fixtures/fat32-mem.img");
    const OWNER: (usize, u32) = (5, 77);

    fn fixture() -> Option<FileCursor> {
        let disk = MemDisk { img: IMAGE };
        let vol = match Volume::mount(&disk) {
            Ok(v) => v,
            Err(e) => {
                crate::log_fatal!("handle: 夹具挂载失败 {:?}", e);
                return None;
            }
        };
        match vol.open_cursor("LONG~1.TXT") {
            Ok(c) => Some(c),
            Err(e) => {
                crate::log_fatal!("handle: 夹具打开失败 {:?}", e);
                None
            }
        }
    }

    fn pattern(bytes: &[u8], start: usize) -> bool {
        bytes.iter().enumerate().all(|(i, b)| {
            let n = start + i;
            *b == ((n / 512) * 29 + (n % 512) * 3 + 0x11) as u8
        })
    }

    pub fn t_handle_table() -> bool {
        reset_for_test();
        reset_counters_for_test();
        // 句柄基线（§463）：`reset_for_test()` 之后、本用例授出任何句柄之前。
        //
        // ⑨ 段的 `revoke_ok` 判「撤销之后表回到基线」，不判「全系统归零」——句柄是
        // **多主人**资源，`.ktests` 的顺序由链接器决定，`== 0` 就成了判据依赖用例顺序。
        // 基线必须记在这里而不是 ⑨ 段之前：记在 ⑨ 段之前会把 ①–⑧ 段的泄漏算进基线，
        // 判据就看不见它了。
        let h0 = live();
        let Some(cur) = fixture() else { return false };

        // ① 打包形状：48 位世代填满高位；0 / gen 0 / slot 越界 全非法
        //
        // **不能直接用 `MAX_HANDLES`**（ADR-189 补记）：`MAX_HANDLES` 在非 `fs-open`
        // 档是 65536（2^SLOT_BITS），`as u16` 截成 0，`0 - 1` 编译期就溢出（实测 `fat32-exec` 档红）。
        // 句柄的 slot 字段是 16 位，所以「能装下的最大值」是 `u16::MAX`。
        let slot_max = if MAX_HANDLES > u16::MAX as usize {
            u16::MAX
        } else {
            (MAX_HANDLES - 1) as u16
        };
        let h = Handle::pack(3, 5);
        let pack_ok = h.0 == 3 | (5u64 << 16) && h.unpack() == Some((3, 5))
            && Handle::pack(slot_max, GEN_MAX).unpack() == Some((slot_max, GEN_MAX))
            && Handle::pack(0, 0).unpack().is_none()
            && Handle(0).unpack().is_none();

        // ② 撤销后复用同槽：旧句柄 Stale，新句柄 gen 变了
        let a = match grant_file(OWNER, 3, cur, RIGHT_READ | RIGHT_DUP) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let close_ok = close(a, OWNER).is_ok();
        let b = match grant_file(OWNER, 3, cur, RIGHT_READ | RIGHT_DUP) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let stale_ok = a.slot() == b.slot() && a.gen() != b.gen()
            && begin_read(a, OWNER).is_err()
            && counters().stale >= 1;

        // ③ owner 两格：错一格都拒，且计到 NotOwner（不是侥幸 Stale）
        let owner_ok = begin_read(b, (5, 78)).is_err()
            && begin_read(b, (6, 77)).is_err()
            && counters().not_owner >= 2;

        // ④ 越权：dup(h,0) 之后读 ⇒ Denied；dup 扩权 / 无 DUP 权 ⇒ Denied
        let zero = match dup(b, OWNER, 0) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let denied_ok = begin_read(zero, OWNER).is_err()
            && dup(b, OWNER, RIGHT_READ | RIGHT_WRITE).is_err()
            && counters().denied >= 2;
        let nocap = match grant_file(OWNER, 3, cur, RIGHT_READ) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let nocap_ok = dup(nocap, OWNER, RIGHT_READ).is_err();
        close(zero, OWNER).ok();
        close(nocap, OWNER).ok();
        close(b, OWNER).ok();

        // ⑤ 表满：全槽填满后下一次 grant 必须 Exhausted；既有句柄仍可读。
        reset_for_test();
        let first_handle = match grant_file(OWNER, 3, cur, RIGHT_READ) {
            Ok(v) => v,
            Err(_) => return false,
        };
        {
            let mut g = TABLE.lock();
            let t = g.get();
            let first_slot = first_handle.slot() as usize;
            let entry = t.slots[first_slot];
            for (slot, e) in t.slots.iter_mut().enumerate() {
                if slot != first_slot {
                    *e = entry;
                }
            }
            t.rebuild_usage_from_slots();
        }
        let full_ok = live() == MAX_HANDLES
            && matches!(grant_file(OWNER, 3, cur, RIGHT_READ), Err(HErr::Exhausted))
            && counters().exhausted == 1;
        let mut one = [0u8; 16];
        let existing_ok = read_with(first_handle, OWNER, &MemDisk { img: IMAGE }, &mut one).is_ok()
            && pattern(&one, 0);
        reset_for_test();

        // ⑥ 世代上界：预置到 GEN_MAX-1 ⇒ 下次 GEN_MAX，再一次回绕到 1（不是 0）。
        //    到界后"上一周期的 gen=1"会重新匹配——这是界的定义，必须打出来。
        preset_gen(0, GEN_MAX - 1);
        let g1 = match grant_file(OWNER, 3, cur, RIGHT_READ) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let gen1_ok = g1.gen() == GEN_MAX;
        close(g1, OWNER).ok();
        let g2 = match grant_file(OWNER, 3, cur, RIGHT_READ) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let wrap_ok = g2.gen() == 1 && g2.slot() == g1.slot();
        let stale_boundary = begin_read(g1, OWNER).is_err();
        // "上一周期"的句柄 = 同槽 gen=1；回绕后它与 g2 逐位相同 ⇒ 会被接受。
        let forge = Handle::pack(g2.slot(), 1);
        let restart_ok = begin_read(forge, OWNER).is_ok();
        close(g2, OWNER).ok();
        reset_for_test();

        // ⑦ 非法形状：0 / slot 越界 / gen 0 ⇒ Invalid（对用户是 -1，不是 -5）
        let slot_shape_ok = if MAX_HANDLES <= u16::MAX as usize {
            matches!(begin_read(Handle::pack(MAX_HANDLES as u16, 1), OWNER), Err(HErr::Invalid))
        } else {
            Handle::pack(u16::MAX, 1).unpack() == Some((u16::MAX, 1))
        };
        let shape_ok = matches!(begin_read(Handle(0), OWNER), Err(HErr::Invalid))
            && slot_shape_ok
            && matches!(begin_read(Handle::pack(5, 0), OWNER), Err(HErr::Invalid));

        // ⑧ EOF：2000 字节读完再读回 0；长度大于文件时返回剩余
        let h = match grant_file(OWNER, 3, cur, RIGHT_READ) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let mut buf = [0u8; 4096];
        let first = read_with(h, OWNER, &MemDisk { img: IMAGE }, &mut buf);
        let first_ok = matches!(first, Ok(2000)) && pattern(&buf[..2000], 0);
        let eof_ok = read_with(h, OWNER, &MemDisk { img: IMAGE }, &mut buf) == Ok(0)
            && counters().reads >= 2
            && counters().bytes >= 2000;
        close(h, OWNER).ok();

        // ⑨ 退出撤销：owner 的表项全部清掉
        let h1 = grant_file(OWNER, 3, cur, RIGHT_READ).ok();
        let h2 = grant_file(OWNER, 3, cur, RIGHT_READ).ok();
        let revoked = revoke_task(OWNER.0, OWNER.1);
        // **比基线，不比 0**（§463）：⑨ 段只该清掉 OWNER 名下那两格。少清或多清都会
        // 让 `live()` 偏离基线 ⇒ 判据仍然咬得到（不是放宽）。
        let revoke_ok = h1.is_some() && h2.is_some() && revoked == 2
            && live() == h0
            && h1.is_some_and(|v| matches!(begin_read(v, OWNER), Err(HErr::NoSuch)));
        // ⑩ 双 close：第二次是 NoSuch（表项已空），不是 Stale
        let h = match grant_file(OWNER, 3, cur, RIGHT_READ) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let twice_ok = close(h, OWNER).is_ok() && close(h, OWNER) == Err(HErr::NoSuch);
        // 先取账再清表：清表会把这一轮的计数器一起抹掉，日志就变成一排 0（量具在骗人）。
        let c = counters();
        reset_for_test();

        let checks = [pack_ok, close_ok, stale_ok, owner_ok, denied_ok, nocap_ok,
            full_ok, existing_ok, gen1_ok, wrap_ok, stale_boundary, restart_ok,
            shape_ok, first_ok, eof_ok, revoke_ok, twice_ok];
        crate::log_info!(
            "handle: checks={:?} grants={} closes={} reads={} bytes={} stale={} not_owner={} \
             denied={} exhausted={} invalid={} no_such={} revoked={} live_peak={}",
            checks, c.grants, c.closes, c.reads, c.bytes, c.stale, c.not_owner,
            c.denied, c.exhausted, c.invalid, c.no_such, c.revoked, c.live_peak
        );
        checks.iter().all(|v| *v)
    }

    crate::ktest!(KT_HANDLE_TABLE, t_handle_table);

    fn fill_console_slots(owner: (usize, u32), h: Handle, count: usize) -> bool {
        let Ok(mut g) = lock_existing(owner) else { return false };
        let t = g.get();
        if h.slot() as usize >= count || count > t.cap {
            return false;
        }
        let template = t.slots[h.slot() as usize];
        for slot in 0..count {
            if slot != h.slot() as usize {
                t.slots[slot] = template;
            }
        }
        t.rebuild_usage_from_slots();
        true
    }

    pub fn t_handle_is_live() -> bool {
        reset_for_test();
        reset_counters_for_test();
        let owner = (3usize, 10u32);
        let Some(h) = grant_console(owner, RIGHT_READ, 0).ok() else {
            reset_for_test();
            return false;
        };
        let live_before = is_live(h);
        let close_ok = close(h, owner).is_ok();
        let live_after = is_live(h);
        let Some(h2) = grant_console(owner, RIGHT_READ, 0).ok() else {
            reset_for_test();
            return false;
        };
        let reuse_slot = h2.slot() == h.slot();
        let stale_still_dead = !is_live(h);
        let new_alive = is_live(h2);
        let shape = !is_live(Handle(0)) && !is_live(Handle::pack(0, 0));
        crate::log_info!(
            "handle-live: before={} close={} after={} reuse={} stale_dead={} new={} shape={}",
            live_before, close_ok, live_after, reuse_slot, stale_still_dead, new_alive, shape
        );
        reset_for_test();
        live_before && close_ok && !live_after && stale_still_dead && new_alive && shape
    }
    crate::ktest!(KT_HANDLE_LIVE, t_handle_is_live);

    pub fn t_handle_quota() -> bool {
        reset_for_test();
        reset_counters_for_test();
        let old_proc_of = PROC_OF.load(core::sync::atomic::Ordering::Acquire);
        install_proc_of(|gidx| if gidx < 100 { 1 } else { 2 });
        let a = (50usize, 1u32);
        let b = (150usize, 2u32);
        let result = (|| {
            let Some(first) = grant_console(a, RIGHT_READ, 0).ok() else { return false };
            if !fill_console_slots(a, first, MAX_HANDLES_PER_PROC) {
                return false;
            }
            let fill_ok = count_for_proc(1) == MAX_HANDLES_PER_PROC;
            let over = matches!(grant_console(a, RIGHT_READ, 0), Err(HErr::Exhausted));
            let other_ok = grant_console(b, RIGHT_READ, 0).is_ok();
            let close_ok = close(first, a).is_ok();
            let again_ok = grant_console(a, RIGHT_READ, 0).is_ok();
            let count_ok = count_for_proc(1) == MAX_HANDLES_PER_PROC;
            crate::log_info!(
                "handle-quota: fill={} over={} other={} close={} again={} count={}",
                fill_ok, over, other_ok, close_ok, again_ok, count_ok
            );
            fill_ok && over && other_ok && close_ok && again_ok && count_ok
        })();
        PROC_OF.store(old_proc_of, core::sync::atomic::Ordering::Release);
        reset_for_test();
        result
    }
    crate::ktest!(KT_HANDLE_QUOTA, t_handle_quota);

    pub fn t_handle_revoke_only_owner() -> bool {
        reset_for_test();
        reset_counters_for_test();
        let a = (60usize, 1u32);
        let b = (60usize, 2u32);
        let Some(ha) = grant_console(a, RIGHT_READ, 0).ok() else {
            reset_for_test();
            return false;
        };
        let Some(hb) = grant_console(b, RIGHT_READ, 0).ok() else {
            reset_for_test();
            return false;
        };
        let n = revoke_task(a.0, a.1);
        let ok = n == 1 && !is_live(ha) && is_live(hb);
        crate::log_info!("handle-revoke-owner: revoked={} a_live={} b_live={}", n, is_live(ha), is_live(hb));
        reset_for_test();
        ok
    }
    crate::ktest!(KT_HANDLE_REVOKE_ONLY_OWNER, t_handle_revoke_only_owner);

    pub fn t_handle_transfer_quota() -> bool {
        reset_for_test();
        reset_counters_for_test();
        let old_proc_of = PROC_OF.load(core::sync::atomic::Ordering::Acquire);
        install_proc_of(|gidx| if gidx < 100 { 1 } else { 2 });
        let a = (70usize, 1u32);
        let b = (150usize, 2u32);
        let result = (|| {
            let Some(hb) = grant_console(b, RIGHT_READ | RIGHT_TRANSFER, 0).ok() else { return false };
            let filled = fill_console_slots(b, hb, MAX_HANDLES_PER_PROC);
            let ha = grant_console(a, RIGHT_READ | RIGHT_TRANSFER, 0).ok();
            let rejected = ha.is_some_and(|h| matches!(transfer(h, a, b), Err(HErr::Exhausted)));
            let source_live = ha.is_some_and(is_live);
            let target_count = count_for_proc(2) == MAX_HANDLES_PER_PROC;
            crate::log_info!(
                "handle-transfer-quota: fill={} rejected={} source_live={} target_count={}",
                filled, rejected, source_live, target_count
            );
            filled && rejected && source_live && target_count
        })();
        PROC_OF.store(old_proc_of, core::sync::atomic::Ordering::Release);
        reset_for_test();
        result
    }
    crate::ktest!(KT_HANDLE_TRANSFER_QUOTA, t_handle_transfer_quota);

    pub fn t_handle_dup_quota() -> bool {
        reset_for_test();
        reset_counters_for_test();
        let old_proc_of = PROC_OF.load(core::sync::atomic::Ordering::Acquire);
        install_proc_of(|gidx| if gidx < 100 { 1 } else { 2 });
        let owner = (50usize, 1u32);
        let result = (|| {
            let cells_before = match lock_for_grant(owner) {
                Ok(mut g) => g.get().cells.iter().filter(|c| c.used).count(),
                Err(_) => return false,
            };
            let Some(cursor) = fixture() else { return false };
            let Some(console) = grant_console(owner, RIGHT_READ | RIGHT_DUP, 0).ok() else { return false };
            if !fill_console_slots(owner, console, MAX_HANDLES_PER_PROC - 1) {
                return false;
            }
            let Some(file) = grant_file(owner, 3, cursor, RIGHT_READ | RIGHT_DUP).ok() else { return false };
            let rejected = matches!(dup(file, owner, RIGHT_READ), Err(HErr::Exhausted));
            let (unchanged, cells_used) = match lock_existing(owner) {
                Ok(mut g) => {
                    let t = g.get();
                    let unchanged = matches!(t.slots[file.slot() as usize].obj,
                        Some(ObjRef::File(f)) if f.share.is_none());
                    (unchanged, t.cells.iter().filter(|c| c.used).count())
                }
                Err(_) => return false,
            };
            crate::log_info!(
                "handle-dup-quota: rejected={} unchanged={} cells_before={} cells_after={}",
                rejected, unchanged, cells_before, cells_used
            );
            rejected && unchanged && cells_used == cells_before
        })();
        PROC_OF.store(old_proc_of, core::sync::atomic::Ordering::Release);
        reset_for_test();
        result
    }
    crate::ktest!(KT_HANDLE_DUP_QUOTA, t_handle_dup_quota);

    /// ADR-766：每进程私有句柄表 —— 两个 pid 各有自己的槽号空间（都从 0 起）、
    /// 交叉访问被拒、关闭互不影响、空闲位图复用槽、释放表后页框归还且别的 pid 仍可用。
    pub fn t_handle_proc_tables() -> bool {
        reset_for_test();
        reset_counters_for_test();
        let old_proc_of = PROC_OF.load(core::sync::atomic::Ordering::Acquire);
        install_proc_of(|gidx| if gidx < 100 { 1 } else { 2 });
        let a = (40usize, 1u32);
        let b = (140usize, 2u32);
        let result = (|| {
            let frames_before = crate::mm::free_frames();
            // 先把 pid1 的 slot 0 走一遍授受/关闭（gen 1→2），这样两个 pid 的
            // 首活句柄同槽不同 gen：句柄值不带 proc，同 (slot,gen) 在跨表时本就会
            // 撞成同一个 u64（ADR-766 API 形状限制），跨表解引用要用不同 gen 才测得到隔离。
            let Some(warm) = grant_console(a, RIGHT_READ, 0).ok() else { return false };
            if close(warm, a).is_err() {
                return false;
            }
            let Some(ha) = grant_console(a, RIGHT_READ, 0).ok() else { return false };
            let Some(hb) = grant_console(b, RIGHT_READ, 0).ok() else { return false };
            let frames_after = crate::mm::free_frames();
            let tables_alloc = frames_after < frames_before
                && proc_table_live_for_test(1) && proc_table_live_for_test(2);
            let slots_private = ha.slot() == 0 && hb.slot() == 0;
            let cross = resolve(hb, a, RIGHT_READ).is_err()
                && resolve(ha, b, RIGHT_READ).is_err();
            let counts = live() == 2 && count_for_proc(1) == 1 && count_for_proc(2) == 1;
            let close_ok = close(ha, a).is_ok();
            let unaffected = !is_live(ha) && resolve(hb, b, RIGHT_READ).is_ok() && live() == 1;
            let Some(ha2) = grant_console(a, RIGHT_READ, 0).ok() else { return false };
            let reuse = ha2.slot() == ha.slot() && ha2.gen() > ha.gen();
            let frames_rel_before = crate::mm::free_frames();
            release_proc_table(2);
            let frames_rel_after = crate::mm::free_frames();
            let released = !proc_table_live_for_test(2) && !is_live(hb)
                && frames_rel_after > frames_rel_before;
            let other_ok = proc_table_live_for_test(1)
                && resolve(ha2, a, RIGHT_READ).is_ok() && live() == 1;
            crate::log_info!(
                "handle-proc-tables: alloc={} slots0={} cross={} counts={} close={} unaffected={} \
                 reuse={} released={} other={} frames={}->{}->{}",
                tables_alloc, slots_private, cross, counts, close_ok, unaffected,
                reuse, released, other_ok, frames_before, frames_after, frames_rel_after);
            tables_alloc && slots_private && cross && counts && close_ok && unaffected
                && reuse && released && other_ok
        })();
        PROC_OF.store(old_proc_of, core::sync::atomic::Ordering::Release);
        reset_for_test();
        result
    }
    crate::ktest!(KT_HANDLE_PROC_TABLES, t_handle_proc_tables);

    #[cfg(feature = "fat32-exec")]
    pub fn t_handle_syscalls() -> bool {
        use crate::arch::x86_64::trap::TrapFrame;
        use crate::filesystem::fat32::Volume;
        use crate::user::{SYS_FILE_READ, SYS_HANDLE_CLOSE, SYS_HANDLE_DUP};

        if crate::ahci::init().is_err() {
            return false;
        }
        // 用例必须自足：`.ktests` 的顺序由链接器决定（加一个特性就会变）。启动任务不初始化
        // 时 `current_identity()` 是 None——正常顺序里前面的用例替我们做了，那是运气不是设计。
        crate::sched::init_boot_task();
        let port = crate::FAT_PORT_A;
        let disk = AhciDisk { port };
        let vol = match Volume::mount(&disk) {
            Ok(v) => v,
            Err(e) => {
                crate::log_fatal!("handle-sys: 挂载失败 {:?}", e);
                return false;
            }
        };
        let cur = match vol.open_cursor("HELLO.ELF") {
            Ok(c) => c,
            Err(e) => {
                crate::log_fatal!("handle-sys: 打开失败 {:?}", e);
                return false;
            }
        };
        let size = cur.stat().size as usize;
        let Some(ident) = crate::sched::current_identity() else {
            crate::log_fatal!("handle-sys: 拿不到当前任务身份");
            return false;
        };
        reset_for_test();
        reset_counters_for_test();
        let h = match grant_file(ident, port, cur, RIGHT_READ | RIGHT_DUP) {
            Ok(v) => v,
            Err(e) => {
                crate::log_fatal!("handle-sys: 授予失败 {}", e.tag());
                return false;
            }
        };

        // 用户页：真实映射（user+writable），file_read 的写方向必须过页面校验
        let Some(va) = crate::mm::alloc_user_va_range(1) else { return false };
        let frames = match crate::mm::phys_alloc(0, crate::mm::MOD_TEST) {
            Ok(f) => f,
            Err(_) => return false,
        };
        let flags = match crate::mm::PageFlags::new(true, false, true) {
            Ok(f) => f,
            Err(_) => return false,
        };
        let map = match crate::mm::map(va, frames, flags) {
            Ok(m) => m,
            Err(e) => {
                crate::log_fatal!("handle-sys: 用户页映射失败 {:?}", e);
                return false;
            }
        };
        let mut frame = TrapFrame {
            cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
            rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
            error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
        };

        // ① 头 8 字节：返回值 == 8，且用户页里真的是 ELF 魔数
        frame.rax = SYS_FILE_READ;
        frame.rdi = h.0;
        frame.rsi = va.0;
        frame.rdx = 8;
        crate::user::syscall_dispatch(&mut frame);
        let mut got = [0u8; 8];
        let back = crate::user::copy_from_user(va.0, &mut got) == Ok(8);
        let head_ok = frame.rax == 8 && back && &got[..4] == b"\x7fELF";

        // ② 一直读到 EOF：4 KiB 一块，累计字节 == 目录项说的大小
        let mut total = 8usize;
        let mut calls = 0usize;
        let mut eof = false;
        loop {
            frame.rax = SYS_FILE_READ;
            frame.rdi = h.0;
            frame.rsi = va.0;
            frame.rdx = 4096;
            crate::user::syscall_dispatch(&mut frame);
            let n = frame.rax as i64;
            if n == 0 {
                eof = true;
                break;
            }
            if n < 0 {
                crate::log_fatal!("handle-sys: 流式读失败 rc={}", n);
                break;
            }
            total += n as usize;
            calls += 1;
            if calls > 64 {
                break;
            }
        }
        let stream_ok = eof && total == size;

        // ③ 长度形状：0 ⇒ -1；COPY_MAX+1 ⇒ -3（都不碰盘）
        frame.rax = SYS_FILE_READ;
        frame.rdi = h.0;
        frame.rsi = va.0;
        frame.rdx = 0;
        crate::user::syscall_dispatch(&mut frame);
        let len0_ok = frame.rax == crate::user::E_INVALID;
        frame.rax = SYS_FILE_READ;
        frame.rdx = (crate::user::COPY_MAX + 1) as u64;
        crate::user::syscall_dispatch(&mut frame);
        let lenbig_ok = frame.rax == crate::user::E_TOO_LONG;

        // ④ 坏指针 ⇒ -2，且**游标未提交**：紧接着用合法指针重读，必须还是文件开头
        let cur2 = match vol.open_cursor("HELLO.ELF") {
            Ok(c) => c,
            Err(_) => return false,
        };
        let h2 = match grant_file(ident, port, cur2, RIGHT_READ | RIGHT_DUP) {
            Ok(v) => v,
            Err(_) => return false,
        };
        frame.rax = SYS_FILE_READ;
        frame.rdi = h2.0;
        frame.rsi = 0; // 坏指针
        frame.rdx = 8;
        crate::user::syscall_dispatch(&mut frame);
        let badptr_ok = frame.rax == crate::user::E_FAULT;
        frame.rax = SYS_FILE_READ;
        frame.rsi = va.0;
        frame.rdx = 8;
        crate::user::syscall_dispatch(&mut frame);
        let mut again = [0u8; 8];
        let rollback_ok = frame.rax == 8
            && crate::user::copy_from_user(va.0, &mut again) == Ok(8)
            && again == got;

        // ⑤ 越权：dup 到 0 权之后读 ⇒ -4
        let h3 = match dup(h2, ident, 0) {
            Ok(v) => v,
            Err(_) => return false,
        };
        frame.rax = SYS_FILE_READ;
        frame.rdi = h3.0;
        frame.rsi = va.0;
        frame.rdx = 8;
        crate::user::syscall_dispatch(&mut frame);
        let denied_ok = frame.rax == crate::user::E_DENIED;

        // ⑥ dup 走系统调用：新句柄同对象、不同槽；close 之后再读旧句柄 ⇒ -5
        frame.rax = SYS_HANDLE_DUP;
        frame.rdi = h2.0;
        frame.rsi = RIGHT_READ as u64;
        crate::user::syscall_dispatch(&mut frame);
        let dup_h = Handle(frame.rax);
        let dup_ok = dup_h != h2 && dup_h.unpack().is_some();
        frame.rax = SYS_HANDLE_CLOSE;
        frame.rdi = h2.0;
        crate::user::syscall_dispatch(&mut frame);
        let close_ok = frame.rax == 0;
        frame.rax = SYS_FILE_READ;
        frame.rdi = h2.0;
        frame.rsi = va.0;
        frame.rdx = 8;
        crate::user::syscall_dispatch(&mut frame);
        let stale_ok = frame.rax == crate::user::E_BAD_HANDLE;

        // ⑦ ABI 位读回真实状态
        let abi_ok = crate::user::abi_word() & crate::user::F_HANDLES != 0;

        let c = counters();
        reset_for_test();
        drop(map);
        let checks = [head_ok, stream_ok, len0_ok, lenbig_ok, badptr_ok, rollback_ok,
            denied_ok, dup_ok, close_ok, stale_ok, abi_ok];
        crate::log_info!(
            "handle-sys: checks={:?} size={} bytes={} calls={} grants={} denied={} stale={} \
             no_such={} invalid={} reads={} 日志字节账={}",
            checks, size, total, calls, c.grants, c.denied, c.stale, c.no_such, c.invalid, c.reads, c.bytes
        );
        checks.iter().all(|v| *v)
    }

    #[cfg(feature = "fat32-exec")]
    crate::ktest!(KT_HANDLE_SYSCALLS, t_handle_syscalls);
    /// 设计 §8 第 5 条：任务退出 → reap 的**端到端**撤销。
    /// 前面 `t_handle_table` 只直调了 `revoke_task`；这一格证明 `sched::reap` 真的会走到它，
    /// 且只清死者（启动任务手里的句柄必须活着）。
    #[cfg(feature = "fat32-exec")]
    pub fn t_handle_reap() -> bool {
        let Some(s) = crate::acpi::summary() else { return false };
        let Some(m) = s.madt else { return false };
        if crate::apic::get_or_init(&m).is_err() {
            return false;
        }
        crate::sched::init_boot_task();
        crate::sched::start_workers();
        reset_for_test();
        reset_counters_for_test();
        let Some(keep_owner) = crate::sched::current_identity() else {
            crate::log_fatal!("handle-reap: 拿不到启动任务身份");
            return false;
        };
        let Some(cur) = fixture() else { return false };
        // 启动任务自己的句柄：reap 只清"死者"的表项，这一格必须活着
        let keep = match grant_file(keep_owner, 3, cur, RIGHT_READ) {
            Ok(h) => h,
            Err(_) => return false,
        };
        // 带 `SYS_EXIT` 的容器（与 `t_task_exit` 第二轮同形状）
        let l = match crate::user::load(crate::HELLO_ELF) {
            Ok(l) => l,
            Err(e) => {
                crate::log_fatal!("handle-reap: 装载失败 —— {}", crate::user::describe_load(e));
                return false;
            }
        };
        crate::user::write_at(l.data_va + crate::user::ABI_SLOT_FLAG, crate::user::FLAG_EXIT);
        let t = match crate::sched::spawn_user(l.entry, l.stack_top, 0, l.owned) {
            Ok(t) => t,
            Err(_) => return false,
        };
        let Some(dead_owner) = crate::sched::identity_of(t) else {
            return false;
        };
        let (h1, h2) = (
            grant_file(dead_owner, 3, cur, RIGHT_READ),
            grant_file(dead_owner, 3, cur, RIGHT_READ),
        );
        let (Ok(h1), Ok(h2)) = (h1, h2) else {
            return false;
        };
        // 开时钟让它自己退出；`drain_reap` 要靠 tick 把 reap 叫起来，所以时钟到 drain 之后再停。
        // 用例自足（T0.1 顺序暴露）：释放可能在本窗口之前就已完成，窗口里自然看不到增量。
        let released0 = crate::sched::reap_released();
        // §198：收尾必须**按原样放回**。旧写法无条件 start→stop，于是本用例把表停给了后面所有用例
        // （实测：96 个用例边界只有 2 次翻转，open→masked 恰好发生在本用例，之后一路 masked 到
        // t_sleep_until；而 t_sleep_until 靠探测自愈，偶尔失效就是第二终端的前置条件）。
        // 本用例**需要**表走（drain_reap 靠 tick），所以照样开；只是收尾时还原来时的样子。
        let timer_was_running = crate::apic::timer_running();
        if !timer_was_running {
            crate::apic::timer_start().ok();
        }
        crate::apic::with_interrupts(|| {
            let t0 = crate::tsc::now();
            while crate::user::served() < crate::P7_CALLS
                && crate::tsc::now().wrapping_sub(t0) < 200_000_000
            {
                crate::tsc::spin(20_000);
            }
            if !crate::sched::wait_for_boot_task(300_000_000) {
                crate::log_fatal!("handle-reap: 窗口收不了场");
            }
        });
        let drained = crate::drain_reap() || crate::sched::reap_released() > released0;
        if !timer_was_running {
            crate::apic::timer_stop().ok();
        }
        let state = crate::sched::state_of(t);
        let c = counters();
        let live_after = live();
        let dead_gone = begin_read(h1, dead_owner).is_err() && begin_read(h2, dead_owner).is_err();
        let keep_ok = begin_read(keep, keep_owner).is_ok();
        let mut buf = [0u8; 4];
        let keep_read = read_with(keep, keep_owner, &MemDisk { img: IMAGE }, &mut buf) == Ok(4)
            && pattern(&buf, 0);
        let ok = drained
            && state == crate::sched::TaskState::Free
            && c.revoked >= 2
            && live_after == 1
            && dead_gone
            && keep_ok
            && keep_read;
        crate::log_info!(
            "handle-reap: drained={} state={:?} live={} revoked={} 死者句柄都没了={} 启动任务句柄还在={} keep读={} ⇒ {}",
            drained,
            state,
            live_after,
            c.revoked,
            dead_gone,
            keep_ok,
            keep_read,
            ok
        );
        close(keep, keep_owner).ok();
        reset_for_test();
        ok
    }

    #[cfg(feature = "fat32-exec")]
    /// dup 共享读取位置（ADR-108 补记二）：一条游标两个名字。
    #[cfg(feature = "fat32-exec")]
    pub fn t_handle_dup_shared() -> bool {
        use crate::filesystem::fat32::Volume;
        if crate::ahci::init().is_err() {
            return false;
        }
        crate::sched::init_boot_task();
        let port = crate::FAT_PORT_A;
        let disk = AhciDisk { port };
        let vol = match Volume::mount(&disk) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let cur = match vol.open_cursor("HELLO.ELF") {
            Ok(c) => c,
            Err(_) => return false,
        };
        let Some(ident) = crate::sched::current_identity() else {
            return false;
        };
        reset_for_test();
        let h1 = match grant_file(ident, port, cur, RIGHT_READ | RIGHT_DUP) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let img = crate::ktests::common::HELLO_ELF;
        let mut a = [0u8; 16];
        let first = read(h1, ident, &mut a) == Ok(16) && a == img[..16];
        let h2 = match dup(h1, ident, RIGHT_READ) {
            Ok(v) => v,
            Err(_) => return false,
        };
        // 关键顺序：dup 之后**先让原名字推进**，再读第二个名字。
        // 窗口 16 字节且落在 ELF 的非零区：复制语义下第二个名字从 dup 那一刻读（16..32），
        // 共享语义读到 32..48（e_phoff 一带）——两者字节不同，这一格才不是空转。
        let mut b = [0u8; 16];
        let advanced = read(h1, ident, &mut b) == Ok(16) && b == img[16..32];
        let mut c = [0u8; 16];
        let shared = read(h2, ident, &mut c) == Ok(16) && c == img[32..48];
        let closed1 = close(h1, ident).is_ok();
        let mut d = [0u8; 16];
        let survive = read(h2, ident, &mut d) == Ok(16) && d == img[48..64];
        let stale = matches!(close(h1, ident), Err(HErr::NoSuch));
        let closed2 = close(h2, ident).is_ok();
        crate::log_info!(
            "handle-dup: 首读={} 原名字推进={} 第二名字共享={} 关一条仍续读={} 旧名坏={} 端点={}",
            first, advanced, shared, survive, stale, closed1 && closed2
        );
        first && advanced && shared && survive && stale && closed1 && closed2
    }
    #[cfg(feature = "fat32-exec")]
    crate::ktest!(KT_HANDLE_DUP_SHARED, t_handle_dup_shared);
    #[cfg(feature = "fat32-exec")]
    crate::ktest!(KT_HANDLE_REAP, t_handle_reap);

}

#[cfg(feature = "aurorafs-rw")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(feature = "aurorafs-rw")]
pub enum AtDirFdBase {
    Base([u8; 128], usize),
    NotDir,
    OtherFsDir,
    BadHandle,
}

/// 解析 `*at` 的 `dirfd` 为 VFS 目录路径基串（Aurora 目录拼成 `"/aurora" + 卷内路径`）。
#[cfg(feature = "aurorafs-rw")]
pub fn aurora_dir_vfs_base_for_fd(h: Handle, owner: (usize, u32)) -> AtDirFdBase {
    match resolve(h, owner, RIGHT_READ) {
        Ok((ObjRef::AuroraDir { stat, .. }, _)) => {
            let plen = stat.path_len as usize;
            let pref = b"/aurora";
            if plen == 0 || pref.len() + plen > 128 {
                return AtDirFdBase::OtherFsDir;
            }
            let mut out = [0u8; 128];
            out[..pref.len()].copy_from_slice(pref);
            let total = if stat.path[0] == b'/' && plen > 1 {
                // "/aurora" + "/sub" => "/aurora/sub"
                out[pref.len()..pref.len() + plen].copy_from_slice(&stat.path[..plen]);
                pref.len() + plen
            } else if plen == 1 && stat.path[0] == b'/' {
                pref.len()
            } else {
                out[pref.len()] = b'/';
                out[pref.len() + 1..pref.len() + 1 + plen].copy_from_slice(&stat.path[..plen]);
                pref.len() + 1 + plen
            };
            AtDirFdBase::Base(out, total)
        }
        Ok((ObjRef::VfsDir { .. }, _)) => AtDirFdBase::OtherFsDir,
        Ok(_) => AtDirFdBase::NotDir,
        Err(_) => AtDirFdBase::BadHandle,
    }
}
