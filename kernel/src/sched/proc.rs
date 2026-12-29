//! W3 P3（ADR-073）：进程与 Job 对象。
//!
//! 今天**没有 syscall**——这些对象只由内核/ktest 直接创建。用户态看不见它们（P4+ 才接）。
//! 形状：定长表 + 显式名单（与 ADR-069 的 resident 同律）；额度只收窄（Q7 裁决）。
//!
//! Q7 裁的是"进程数 + 页数"两项额度。**本轮只落进程数那一项的用量计量**：页数要有
//! "进程名下有哪些页"才有得可加，而进程到 AS/VMO 的归属是 P4 的东西。所以 `max_pages`
//! 现在只参与**子 Job 收窄**这条检查，用量与超页拒绝留到 P4（写在 ADR-073 的"本轮没做"里）。
//!
//! 锁的三条分界（硬约束 6：故障路径不等锁）：
//! - **表结构**（占槽/还槽/额度）只在 VMM(20) 内改：`job_create`、`proc_create`、
//!   `proc_attach_thread`、`proc_reap`、`proc_discard`、`job_destroy`、`reset_for_test`；
//! - **收工出口**（`proc_thread_exited`）可能被故障路径调到，那里 VMM 可能已被本 CPU 持有，
//!   所以它一个锁都不取，只动原子量（`used`/`threads`/`signal`）。
//!   代价是额度要等到 `proc_reap` 才归还——这正是主流的"僵尸仍占额度"口径：
//!   记录必须在等待者读到结局之后才消失，否则退出码无处可读。
//! - **计数读数**（`proc_count`/`job_count`）也不取锁：用例收尾的扫描（`main.rs::finish_sweep`）
//!   按 ADR-069 是"只读快照、不拿锁"的，为此两张表的 `used` 都是 `AtomicBool`。

use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering, AtomicU64, AtomicUsize};
#[cfg(feature = "handles")]
use core::sync::atomic::AtomicU8;
use crate::mm;

pub const MAX_PROCESSES: usize = 32768;
#[cfg(feature = "handles")]
const _: () = assert!(crate::capability::handle::PROC_TABLE_SLOTS >= MAX_PROCESSES);
#[cfg(feature = "handles")]
const _: () = assert!(NO_PROC == u16::MAX);
pub const MAX_JOBS: usize = 1024;
/// Task.proc_id 的"无进程"哨兵。
pub const NO_PROC: u16 = 0xFFFF;
/// ADR-903（S2.4 续）：每进程 cwd 路径缓冲池的槽数。
///
/// 与 fd 表同一条纪律：**不把 256 B 内嵌进 32768 个 ProcEntry**（那是 8 MiB 静态表）。
/// cwd 用按需槽：只有 chdir 离开 `/` 的进程才占一格，`/` 用 `NO_CWD` 哨兵。
/// 64 格 x 256 B = 16 KiB 固定池，足够覆盖当前产品/测试并发切目录的进程数；
/// 满池时 chdir/带非根 cwd 的子进程创建显式失败（不静默退回 `/`）。
pub const MAX_CWD_SLOTS: usize = 64;
/// 单个 cwd 路径字节上限（与 `vfs_ro::PATH_MAX` 同值；不含结尾 NUL）。
pub const CWD_MAX: usize = 256;
const NO_CWD: u16 = 0xFFFF;

/// fd 表本体占的字节数（ADR-180）。**`mm::release_fd_table` 要它来算页数**。
///
/// 为什么这里写数字而不是读 `handle::FD_TABLE_INIT`：`sched` 已经依赖 `capability`，
/// 但 `mm` 不依赖 `capability`；`release_fd_table` 在 `mm` 侧，所以字节数由**调用方**给。
/// 必须与 `handle::FD_TABLE_INIT * size_of::<u64>()` 相等（64 * 8 = 512）。
const FD_TABLE_BYTES: usize = 64 * 8;
/// `proc_reap` 实际归还 fd 表的次数（判据证人；不参与控制流）。
pub static PROC_REAP_FD_RELEASES: AtomicU64 = AtomicU64::new(0);
pub fn proc_reap_fd_releases() -> u64 { PROC_REAP_FD_RELEASES.load(Ordering::Relaxed) }
/// `ProcEntry::aspace` 的"这个进程还没有地址空间"哨兵（与 `sched::NO_ASPACE` 同值不同模块）。
pub const NO_ASPACE: u16 = 0xFFFF;
/// `ProcEntry::stdio_state` 的三个取值（见字段注释）。
#[cfg(feature = "handles")]
const STDIO_NONE: u8 = 0;
#[cfg(feature = "handles")]
const STDIO_BUSY: u8 = 1;
#[cfg(feature = "handles")]
const STDIO_DONE: u8 = 2;
/// signal：bit31 = 0 表示还在跑。
const SIG_RUNNING: u32 = 0;
/// signal：bit31 = 1 表示已终止，低 31 位是退出码。
const SIG_TERMINATED: u32 = 1 << 31;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcError {
    TableFull,
    NoSuchJob,
    /// 状态不允许：子 Job 放大额度、收还在跑的进程、销毁名下还有进程的 Job。
    Denied,
    QuotaProcs,
    /// 页额度用尽（P6b 余下：`used_pages + n > max_pages`）。与 `QuotaProcs` 分开，
    /// 因为"进程数满"与"页数满"是两条不同的额度，判据要能分辨是哪一条拒的。
    QuotaPages,
    NoSuchProc,
    /// 想往一个已进入终止态的进程上挂线程。
    AlreadyTerminated,
    InvalidArgument,
    /// 物理内存不足（ADR-180：fd 表首次分配失败）。
    /// 与 `TableFull` 分开：那是「进程表满了」，这是「表本身分不出来」。
    NoMem,
}

// ---------------------------------------------------------------- 两张表

struct JobEntry {
    used: AtomicBool,
    /// **对象世代号**（P5c-1，ADR-075 决策 4 的补充）。`job_create` 在旧值上 +1，
    /// `job_destroy` **不清零也不复位** ⇒ 槽位被复用时旧值仍然对不上。
    /// 句柄表里存的是 `(slot, gen)` 两格：只有槽号对、世代不对 ⇒ `NoSuch`（保守拒绝），
    /// 这一位是"句柄不能指着别人新造的 Job"的唯一凭据，`used` 单独不够。
    gen: u32,
    max_procs: u32,
    /// 页额度上限。子 Job 只能收窄（Q7），用量计量见 `used_pages`。
    max_pages: u64,
    /// **已记账的页数**（P6b 余下）。记的是"铺进本 Job 名下某个进程 AS 的映射页数"：
    /// 记账点在 `user.rs` 的 14 号（映射成功之后），退账点在 `sched` 的释放路径
    /// （`release_owned` / `own_current` 满而丢弃）——**退还故意不放 mm**：
    /// `AspaceMapping::drop` 在 `memory` 模块里，让它调 `proc` 就是 `memory → sched` 的新边，
    /// 而 `sched → memory` 已存在 ⇒ 会把 `sched` 拖进冻结的核心环（P5c-1 实测过同形状）。
    used_pages: u64,
    used_procs: u32,
}

struct ProcEntry {
    used: AtomicBool,
    /// 同 `JobEntry::gen`（P5c-1）：`proc_create` +1，销毁不复位。
    gen: u32,
    /// 只在 `used` 为真期间有效；由 `proc_create` 在 VMM 内写，`proc_reap`/`proc_discard` 在 VMM 内读。
    job: u16,
    /// 父进程号（ADR-837：任务监视器进程树用）。创建时写入，销毁随槽复位；无父为 `NO_PROC`。
    /// ADR-873：改成原子量，`proc_thread_exited` 在锁外读它决定 SIGCHLD 目标。
    parent_pid: AtomicU16,
    /// 父进程创建时的世代（ADR-873）：子进程收工时校验父槽没有被复用。
    parent_gen: AtomicU32,
    threads: AtomicU16,
    signal: AtomicU32,
    /// 这个进程名下那张 AS 的 `(槽号, 世代)`（P5c-3a，ADR-075 决策 8）。
    /// **主人是这张表**，不是 RAII 柄：`AspaceHandle` 是 non-Copy 且 Drop 里要取 VMM，
    /// 放进表里既不能 const 初始化也不能在锁内丢（P1 撞过）。销毁走 `mm::aspace_destroy`，
    /// 而且**必须在放掉 VMM 之后**调（它自己要取 VMM，锁内调就是重入 ⇒ L4）。
    aspace: u16,
    as_gen: u32,
    /// 这个进程的 fd 表（ADR-180）。**存的是 HHDM 虚地址，不是内嵌数组**。
    ///
    /// 为什么不内嵌 `[u64; 64]`：256 B x 32768 进程 = 16 MiB `.bss`，
    /// 正是 ADR-179 撞过的坑。Linux 的 `files_struct` 也是按需分配的。
    /// 0 = 还没分配（首次 `install`/`preset_std` 时才分）。
    fd_table: AtomicU64,
    /// fd 表的**当前容量**（ADR-180 未决 3 落地）。0 = 还没分配。
    ///
    /// **为什么要单独存**：`handle::FdTable` 只是那块内存的一个视图，
    /// 而 `ProcEntry` 是主人。扩容后容量不再是编译期常量 `FD_TABLE_INIT`，
    /// 必须有人记住「现在多大」，否则重建视图时只看得见前 64 格。
    fd_cap: AtomicUsize,
    /// 0/1/2 预置状态（ADR-187 惰性预置）：`STDIO_NONE` → `STDIO_BUSY` → `STDIO_DONE`。
    ///
    /// **为什么放在这里而不是 `user.rs` 里一张并行数组**：原来的 `STDIO_DONE: [AtomicBool; 64]`
    /// 按 **pid 下标**，pid ≥ 64 的进程永远没有 stdio；槽被 `proc_reap` 复用之后旧标记仍为 true，
    /// 新进程误判"已预置"而跳过。状态挂在 `ProcEntry` 上，`proc_reap`/`proc_discard` 的
    /// `*p = PROC_EMPTY` 会让它**随槽一起复位**，不需要任何额外的清除代码，也没有 64 的上限。
    ///
    /// **为什么是三态而不是一个布尔**：同一进程可有多个线程（15 号可对同一进程多次调用）。
    /// 布尔"认领即置位"会让落败线程在认领者还没预置完时就继续走、读到空 fd 表而回 `E_BAD_FD`；
    /// 三态让落败者能分辨"正在做"并等到 `DONE`。
    #[cfg(feature = "handles")]
    stdio_state: AtomicU8,
    /// ADR-903：当前工作目录池槽号；`NO_CWD` 表示 `/`。非原子，只在 VMM(20) 内读写
    /// （sys_getcwd/sys_chdir 走公开接口时也在 VMM 内拷出/改写）。
    cwd: u16,
}

/// ADR-903：一格 cwd 路径。按需分配、随进程 reap/discard 归还。
#[derive(Clone, Copy)]
struct CwdSlot {
    used: bool,
    len: u16,
    text: [u8; CWD_MAX],
}
const CWD_EMPTY: CwdSlot = CwdSlot { used: false, len: 0, text: [0u8; CWD_MAX] };

const JOB_EMPTY: JobEntry = JobEntry {
    used: AtomicBool::new(false),
    gen: 0,
    max_procs: 0,
    max_pages: 0,
    used_pages: 0,
    used_procs: 0,
};

const PROC_EMPTY: ProcEntry = ProcEntry {
    used: AtomicBool::new(false),
    gen: 0,
    aspace: NO_ASPACE,
    as_gen: 0,
    job: 0,
    parent_pid: AtomicU16::new(NO_PROC),
    parent_gen: AtomicU32::new(0),
    threads: AtomicU16::new(0),
    signal: AtomicU32::new(SIG_RUNNING),
    fd_table: AtomicU64::new(0),
    fd_cap: AtomicUsize::new(0),
    #[cfg(feature = "handles")]
    stdio_state: AtomicU8::new(STDIO_NONE),
    cwd: NO_CWD,
};

struct ProcState {
    procs: [ProcEntry; MAX_PROCESSES],
    jobs: [JobEntry; MAX_JOBS],
    cwd_slots: [CwdSlot; MAX_CWD_SLOTS],
}

struct StateCell(core::cell::UnsafeCell<ProcState>);
// SAFETY: 非原子字段（`job`、`max_*`、`used_procs`）只在 VMM(20) 内读写；
// `used`/`threads`/`signal` 是原子量，收工出口与等待方、收尾扫描在锁外碰它们（见模块头的三条分界）。
// 互斥由 VMM 提供，可见性由 Ordering 提供。
unsafe impl Sync for StateCell {}

static S: StateCell = StateCell(core::cell::UnsafeCell::new(ProcState {
    // 用 `[X; N]` 而不是逐项列出：容量改一次就要改 N 个字面量，那种写法一定会漏。
    procs: [PROC_EMPTY; MAX_PROCESSES],
    jobs: [JOB_EMPTY; MAX_JOBS],
    cwd_slots: [CWD_EMPTY; MAX_CWD_SLOTS],
}));

/// 持 VMM 时的表引用。
fn st() -> &'static mut ProcState {
    // SAFETY: 调用方持 VMM（本模块所有表操作都在 with_vmm_lock 闭包里）
    unsafe { &mut *S.0.get() }
}

/// 锁外的表引用：**只允许碰原子字段**。
fn st_atomic() -> &'static ProcState {
    // SAFETY: 见上面 Sync 的论证。调用方（proc_thread_exited / proc_signal / 两个 count）
    // 只读 used、只读写 threads/signal/parent_pid/parent_gen，不读非原子的 job，也不碰 jobs 表的其余字段。
    unsafe { &*S.0.get() }
}

fn alive_flag(f: &AtomicBool) -> bool {
    f.load(Ordering::Acquire)
}

// ---------------------------------------------------------------- 创建 / 销毁

/// 创建一个 Job（根 Job 传 `None`）。子 Job 的额度只能收窄（Q7）。
pub fn job_create(parent: Option<u16>, max_procs: u32, max_pages: u64) -> Result<u16, ProcError> {
    if max_procs == 0 {
        return Err(ProcError::InvalidArgument);
    }
    mm::with_vmm_lock(|| {
        let s = st();
        if let Some(p) = parent {
            let pe = s.jobs.get(p as usize).ok_or(ProcError::NoSuchJob)?;
            if !alive_flag(&pe.used) {
                return Err(ProcError::NoSuchJob);
            }
            if max_procs > pe.max_procs || max_pages > pe.max_pages {
                return Err(ProcError::Denied);
            }
        }
        let slot = s.jobs.iter().position(|j| !alive_flag(&j.used)).ok_or(ProcError::TableFull)?;
        s.jobs[slot] = JobEntry {
            used: AtomicBool::new(true),
            gen: s.jobs[slot].gen.wrapping_add(1),
            max_procs,
            max_pages,
            used_pages: 0,
            used_procs: 0,
        };
        Ok(slot as u16)
    })
}

/// 创建一个进程，占住 Job 的一个进程额度。返回进程表槽号。
pub fn proc_create(job: u16) -> Result<u16, ProcError> {
    proc_create_with_parent(job, NO_PROC)
}

/// 建一个带父进程号的进程（ADR-837：任务监视器进程树）。
///
/// 与 `proc_create` 的差别只有 `parent_pid` 一格；不改变额度、地址空间或调度语义。
pub fn proc_create_with_parent(job: u16, parent_pid: u16) -> Result<u16, ProcError> {
    // ADR-180：fd 表**懒分配**——`proc_create` 不预分配，首次用到时才分。
    //
    // 为什么不是创建时就分：每个进程 1 页，而 `t_proc_job_wait` 这类用例
    // 会建很多进程再逐个收，中间态必然「分了还没收」⇒ `free_frames` 比基线少，
    // 下游的 `baseline=false` 就被顶红（实测 `free101500->101498`）。
    //
    // 懒分配让「建了进程但没开文件」零成本，这也是 Linux `files_struct` 的语义：
    // `copy_files` 只在真正需要时复制/创建。
    mm::with_vmm_lock(|| {
        let s = st();
        // ADR-903：子进程继承父进程 cwd（Linux fork 语义）。先把父路径抄到栈上，
        // 再改表，避免同时借 `procs` 的两个槽；父 cwd 为 `/` 时不占池槽。
        let mut inherit = [0u8; CWD_MAX];
        let mut inherit_len = 0usize;
        if parent_pid != NO_PROC {
            if let Some(pp) = s.procs.get(parent_pid as usize) {
                if alive_flag(&pp.used) && pp.cwd != NO_CWD {
                    if let Some(cs) = s.cwd_slots.get(pp.cwd as usize) {
                        if cs.used && cs.len > 0 && cs.len as usize <= CWD_MAX {
                            inherit_len = cs.len as usize;
                            inherit[..inherit_len].copy_from_slice(&cs.text[..inherit_len]);
                        }
                    }
                }
            }
        }
        let (max_procs, used_procs) = {
            let j = s.jobs.get(job as usize).ok_or(ProcError::NoSuchJob)?;
            if !alive_flag(&j.used) {
                return Err(ProcError::NoSuchJob);
            }
            (j.max_procs, j.used_procs)
        };
        if used_procs >= max_procs {
            return Err(ProcError::QuotaProcs);
        }
        let slot = s
            .procs
            .iter()
            .position(|p| !alive_flag(&p.used))
            .ok_or(ProcError::TableFull)?;
        let parent_gen = if parent_pid == NO_PROC {
            0
        } else {
            s.procs
                .get(parent_pid as usize)
                .filter(|p| alive_flag(&p.used))
                .map_or(0, |p| p.gen)
        };
        let cwd_slot = if inherit_len == 0 {
            NO_CWD
        } else {
            cwd_slot_alloc(s, &inherit[..inherit_len]).ok_or(ProcError::NoMem)?
        };
        s.procs[slot].gen = s.procs[slot].gen.wrapping_add(1);
        s.procs[slot].job = job;
        s.procs[slot].parent_pid.store(parent_pid, Ordering::Relaxed);
        s.procs[slot].parent_gen.store(parent_gen, Ordering::Relaxed);
        s.procs[slot].threads.store(0, Ordering::Relaxed);
        s.procs[slot].signal.store(SIG_RUNNING, Ordering::Relaxed);
        s.procs[slot].cwd = cwd_slot;
        s.procs[slot].used.store(true, Ordering::Release);
        if let Some(j) = s.jobs.get_mut(job as usize) {
            j.used_procs += 1;
        }
        Ok(slot as u16)
    })
}

/// ADR-903：在池里找一格空槽写入 `path`。调用方持 VMM。
fn cwd_slot_alloc(s: &mut ProcState, path: &[u8]) -> Option<u16> {
    if path.is_empty() || path.len() > CWD_MAX {
        return None;
    }
    let idx = s.cwd_slots.iter().position(|c| !c.used)?;
    let c = &mut s.cwd_slots[idx];
    c.used = true;
    c.len = path.len() as u16;
    c.text[..path.len()].copy_from_slice(path);
    Some(idx as u16)
}

/// ADR-903：归还一格 cwd 槽。调用方持 VMM。
fn cwd_slot_free(s: &mut ProcState, slot: u16) {
    if slot == NO_CWD {
        return;
    }
    if let Some(c) = s.cwd_slots.get_mut(slot as usize) {
        *c = CWD_EMPTY;
    }
}

/// ADR-903：把进程 cwd 写到 `out`，返回字节数（不含 NUL；根目录为 `/`）。
/// 进程不存在/无 cwd 时也返回 `/`（内核线程等调用方没有别的合理起点）。
pub fn proc_get_cwd(proc_id: u16, out: &mut [u8]) -> usize {
    mm::with_vmm_lock(|| {
        let s = st();
        if let Some(p) = s.procs.get(proc_id as usize) {
            if alive_flag(&p.used) && p.cwd != NO_CWD {
                if let Some(c) = s.cwd_slots.get(p.cwd as usize) {
                    if c.used {
                        let n = c.len as usize;
                        if n > 0 && n <= out.len() {
                            out[..n].copy_from_slice(&c.text[..n]);
                            return n;
                        }
                    }
                }
            }
        }
        if !out.is_empty() {
            out[0] = b'/';
            1
        } else {
            0
        }
    })
}

/// ADR-903：设置进程 cwd 为已归一化的绝对路径。`/` 释放槽位；超长/满池显式失败。
pub fn proc_set_cwd(proc_id: u16, path: &[u8]) -> Result<(), ProcError> {
    if path.is_empty() || path[0] != b'/' || path.len() > CWD_MAX {
        return Err(ProcError::InvalidArgument);
    }
    mm::with_vmm_lock(|| {
        let s = st();
        let old = {
            let p = s.procs.get(proc_id as usize).ok_or(ProcError::NoSuchProc)?;
            if !alive_flag(&p.used) {
                return Err(ProcError::NoSuchProc);
            }
            p.cwd
        };
        if path == b"/" {
            let p = s.procs.get_mut(proc_id as usize).ok_or(ProcError::NoSuchProc)?;
            p.cwd = NO_CWD;
            cwd_slot_free(s, old);
            return Ok(());
        }
        if old != NO_CWD {
            if let Some(c) = s.cwd_slots.get_mut(old as usize) {
                if c.used {
                    c.len = path.len() as u16;
                    c.text[..path.len()].copy_from_slice(path);
                    return Ok(());
                }
            }
        }
        let slot = cwd_slot_alloc(s, path).ok_or(ProcError::NoMem)?;
        let p = s.procs.get_mut(proc_id as usize).ok_or(ProcError::NoSuchProc)?;
        p.cwd = slot;
        Ok(())
    })
}

/// ADR-903：当前任务所属进程的 cwd 路径。调度器/句柄层未起时回 `/`。
pub fn current_cwd(out: &mut [u8]) -> usize {
    let pid = crate::sched::proc_id_of(crate::sched::current_id());
    proc_get_cwd(pid, out)
}

/// ADR-903：测试/调试读 cwd 槽占用数（不参与控制流）。
pub fn cwd_slots_used() -> usize {
    mm::with_vmm_lock(|| st().cwd_slots.iter().filter(|c| c.used).count())
}

/// 撤掉一次登记（**只给创建失败的回滚路径用**，P5c-3）。
/// 与 `proc_thread_exited` 的差别：那条是"线程真的跑完并收工"，会写结局信号；
/// 这条是"线程根本没建起来"，只把计数减回去，**不碰 signal**——
/// 否则一次失败的 thread_create 会把整个进程标成已终止。
pub fn proc_detach_thread(proc_id: u16) -> Result<(), ProcError> {
    mm::with_vmm_lock(|| {
        let s = st();
        let p = s.procs.get_mut(proc_id as usize).ok_or(ProcError::NoSuchProc)?;
        if !alive_flag(&p.used) {
            return Err(ProcError::NoSuchProc);
        }
        let n = p.threads.load(Ordering::Acquire);
        if n == 0 {
            return Err(ProcError::Denied);
        }
        p.threads.store(n - 1, Ordering::Release);
        Ok(())
    })
}

/// 给进程登记一条线程（**在 `spawn` 之前**调：反序的话任务可能两步之间就跑完了，
/// 那条边看到的是 `NO_PROC`，计数永远减不到）。
pub fn proc_attach_thread(proc_id: u16) -> Result<(), ProcError> {
    mm::with_vmm_lock(|| {
        let s = st();
        let p = s.procs.get_mut(proc_id as usize).ok_or(ProcError::NoSuchProc)?;
        if !alive_flag(&p.used) {
            return Err(ProcError::NoSuchProc);
        }
        if p.signal.load(Ordering::Relaxed) & SIG_TERMINATED != 0 {
            return Err(ProcError::AlreadyTerminated);
        }
        p.threads.fetch_add(1, Ordering::AcqRel);
        Ok(())
    })
}

/// 子进程收工记录（ADR-873/878）：给父进程投递 SIGCHLD 时带上子 pid 与退出码，
/// 供 `siginfo_t` 的 `si_pid`/`si_code`/`si_status` 使用。
#[derive(Clone, Copy)]
pub struct ChildExit {
    pub parent_pid: u16,
    pub parent_gen: u32,
    pub child_pid: u16,
    pub exit_code: u32,
    /// ADR-879：末线程退出是否走 `Action::Core` 默认路径（决定 SIGCHLD 是 CLD_DUMPED 还是 CLD_KILLED）。
    pub dumped: bool,
}

/// 收工出口调：**不取锁**。减线程计数；最后一条线程退出时把进程置成终止态（僵尸）。
/// 额度与槽位留到 `proc_reap` 才还。
///
/// ADR-873/878：**只在最后一条线程退出时**返回 `Some(ChildExit)`，
/// 由调度层在放掉 RUNQ 之后给父进程投递携带子 pid/退出码的 SIGCHLD；先读父身份再
/// 发布终止信号，避免与紧跟着的 `proc_reap` 复位槽位竞争。
pub fn proc_thread_exited(proc_id: u16, exit_code: u32) -> Option<ChildExit> {
    proc_thread_exited_ex(proc_id, exit_code, false)
}

/// ADR-879：带 `dumped` 标记的线程退出记账（`dumped` 不改 `exit_code` 数值本身）。
pub fn proc_thread_exited_ex(proc_id: u16, exit_code: u32, dumped: bool) -> Option<ChildExit> {
    if proc_id == NO_PROC {
        return None;
    }
    let s = st_atomic();
    let p = s.procs.get(proc_id as usize)?;
    if !alive_flag(&p.used) {
        return None;
    }
    // 每条线程都要减，只有最后一条置 signal；置过之后再减不覆盖结局。
    let prev = p.threads.fetch_sub(1, Ordering::AcqRel);
    if prev <= 1 {
        let ppid = p.parent_pid.load(Ordering::Relaxed);
        let pgen = p.parent_gen.load(Ordering::Relaxed);
        p.signal.store(SIG_TERMINATED | (exit_code & !SIG_TERMINATED), Ordering::Release);
        if prev == 1 && ppid != NO_PROC && pgen != 0 {
            return Some(ChildExit {
                parent_pid: ppid,
                parent_gen: pgen,
                child_pid: proc_id,
                exit_code,
                dumped,
            });
        }
    }
    None
}

/// 一张进程快照（ADR-132：27/28 号共用）。**全整数、不含指针**。
///
/// `aspace` 是给调用方查页数用的**内部**字段（`mm::aspace_mapped_pages` 自己要取 VMM，
/// 不能在持锁的这里调），**不写进用户记录**——用户拿到的只有 pid/gen/计数/状态。
#[derive(Clone, Copy)]
pub struct ProcInfo {
    /// 槽号（就是今天的 pid）。
    pub pid: u16,
    /// 世代号（句柄里那一位的来源）。
    pub gen: u32,
    /// 还活着的线程数。
    pub threads: u16,
    /// 所属 Job 的槽号（枚举按它过滤）。
    pub job: u16,
    /// 是否已终止（僵尸也算终止：结局已定，只等 reap）。
    pub terminated: bool,
    /// 终止时的退出码（活着时无意义）。
    pub exit_code: u32,
    /// 名下那张 AS 的槽号（**内部用**，调用方查完页数就丢）。
    pub aspace: u16,
    /// 父进程号（ADR-837）；无父为 `NO_PROC`。
    pub parent_pid: u16,
}

/// 进程表容量（27 号枚举的游标上界）。
#[must_use]
pub const fn proc_slots() -> usize {
    MAX_PROCESSES
}

/// 读第 `idx` 槽的快照：空槽返回 `None`。
///
/// 取 VMM 只为读 `job`/`aspace` 这两格非原子字段；`threads`/`signal` 是原子量，
/// 与 `proc_thread_exited` 的分界一致（判据可能读到"刚终止"的瞬时值，那是允许的）。
#[must_use]
pub fn proc_info(idx: usize) -> Option<ProcInfo> {
    let live = mm::with_vmm_lock(|| {
        let s = st();
        let e = s.procs.get(idx)?;
        if !alive_flag(&e.used) {
            return None;
        }
        let sig = e.signal.load(Ordering::Acquire);
        Some((e.gen, e.job, e.aspace, e.parent_pid.load(Ordering::Acquire), e.threads.load(Ordering::Acquire), sig))
    });
    let (gen, job, aspace, parent_pid, threads, sig) = live?;
    Some(ProcInfo {
        pid: idx as u16,
        gen,
        threads,
        job,
        terminated: sig & SIG_TERMINATED != 0,
        exit_code: sig & !SIG_TERMINATED,
        aspace,
        parent_pid,
    })
}

/// 收走一个**已终止**的进程（僵尸）：还额度、清槽，返回退出码。
/// 只在进程上下文里调（取 VMM），**不在故障路径上**。
pub fn proc_reap(proc_id: u16) -> Result<u32, ProcError> {
    proc_reap_inner(proc_id, None)
}

/// 带世代校验的 `proc_reap`：句柄解析与清槽之间若槽位被复用，旧句柄不能收掉新进程。
pub fn proc_reap_gen(proc_id: u16, expected_gen: u32) -> Result<u32, ProcError> {
    proc_reap_inner(proc_id, Some(expected_gen))
}

/// ADR-891：/proc/processes 的 provider 适配器——把 `ProcInfo` 的整数观测子集填进
/// 内容层 `ProcRow`。只在 proc-dev 档编译；boot 期由 integration 一次性安装进
/// `proc_dev` 的 Once 槽（proc_dev 编译期不依赖 sched，避免新 SCC）。
#[cfg(feature = "proc-dev")]
pub fn proc_row_for_dev(idx: usize) -> Option<crate::proc_dev::ProcRow> {
    let i = proc_info(idx)?;
    Some(crate::proc_dev::ProcRow {
        pid: i.pid,
        gen: i.gen,
        threads: i.threads,
        job: i.job,
        terminated: i.terminated,
        exit_code: i.exit_code,
        parent: i.parent_pid,
    })
}

fn proc_reap_inner(proc_id: u16, expected_gen: Option<u32>) -> Result<u32, ProcError> {
    let reaped = mm::with_vmm_lock(|| {
        let s = st();
        let p = s.procs.get_mut(proc_id as usize).ok_or(ProcError::NoSuchProc)?;
        if !alive_flag(&p.used) {
            return Err(ProcError::NoSuchProc);
        }
        if let Some(want) = expected_gen {
            if p.gen != want {
                return Err(ProcError::NoSuchProc);
            }
        }
        let sig = p.signal.load(Ordering::Acquire);
        if sig & SIG_TERMINATED == 0 {
            return Err(ProcError::Denied);
        }
        let code = sig & !SIG_TERMINATED;
        let job = p.job;
        let aspace = p.aspace;
        let mapped_pages = if aspace == NO_ASPACE { 0 } else { mm::aspace_mapped_pages_locked(aspace).unwrap_or(0) as u64 };
        // **gen 必须活过销毁**（P5c-3a 修的那条 ABA）：整项写回 EMPTY 会把 gen 复位成 0，
        // 下一次 create 又变 1 ⇒ 旧句柄的 `(slot, gen)` 重新匹配上。
        let gen = p.gen;
        // ADR-903：cwd 池槽随进程记录一起归还（槽池与进程表同在 VMM 内）。
        let cwd_slot = p.cwd;
        // ADR-270：fd 表要跟着进程一起还。**这是 ADR-180 引入 fd 表时漏改的既有缺陷**：
        // `proc_discard` 归还了它，`proc_reap` 没有 ⇒ 每个用过 fd 表（fd_install/fd_lookup/fd_io，
        // 即任何走 stdio 的程序）的进程 reap 一次就永久漏一页。
        // 与 `proc_discard` 同一纪律：只在锁内把地址抄出来，**放锁之后**还（归还走 PMM(30)，
        // 在 VMM(20) 内取会在 `frame_put` 失败回头记账时反向嵌套 ⇒ L4）。
        // 变异 `fault-reap-leak-fdtable`：不抄地址 ⇒ 复现旧缺陷，`t_proc_reap_syscall` 的页数格必红。
        let fd_base = if cfg!(feature = "fault-reap-leak-fdtable") { 0 } else { p.fd_table.load(Ordering::Acquire) };
        let fd_bytes = if cfg!(feature = "fault-reap-leak-fdtable") {
            0
        } else {
            p.fd_cap.load(Ordering::Acquire).saturating_mul(core::mem::size_of::<u64>())
        };
        *p = PROC_EMPTY;
        p.gen = gen;
        cwd_slot_free(s, cwd_slot);
        if let Some(j) = s.jobs.get_mut(job as usize) {
            j.used_procs = j.used_procs.saturating_sub(1);
        }
        Ok((code, job, aspace, mapped_pages, fd_base, fd_bytes))
    })?;
    let (code, job, aspace, mapped_pages, fd_base, fd_bytes) = reaped;
    // 锁外销毁：`aspace_destroy` 自己取 VMM，留在上面那个闭包里就是重入
    if aspace != NO_ASPACE {
        mm::aspace_destroy(aspace);
        job_refund_pages(job, mapped_pages);
    }
    // fd 表：锁外归还。0 = 从没分配过，不必还。
    if fd_base != 0 && fd_bytes != 0 {
        mm::release_fd_table(fd_base, fd_bytes);
        PROC_REAP_FD_RELEASES.fetch_add(1, Ordering::Relaxed);
    }
    // ADR-766：pid 槽位回收前释放私有句柄表（锁外，页框走 PMM(30)）。
    #[cfg(feature = "handles")]
    crate::capability::handle::release_proc_table(proc_id);
    Ok(code)
}

/// 回滚一条**还没起过线程**的进程记录（占额度的动作已经发生，线程创建失败要能退回去）。
/// 有线程或已终止的一律拒绝——那种结局只能走 `proc_reap`。
#[inline(always)]
pub fn proc_discard(proc_id: u16) -> Result<(), ProcError> {
    let (cleaned, _) = proc_finish_empty(proc_id, None, 0)?;
    let Some((aspace, fd_base, fd_bytes)) = cleaned else {
        return Ok(());
    };
    if aspace != NO_ASPACE {
        mm::aspace_destroy(aspace);
    }
    if fd_base != 0 && fd_bytes != 0 {
        mm::release_fd_table(fd_base, fd_bytes);
    }
    // ADR-766：启动失败/从未起线程的半成品同样可能已拿到句柄（如 SELF_*），一并释放私有表。
    #[cfg(feature = "handles")]
    crate::capability::handle::release_proc_table(proc_id);
    Ok(())
}

/// 把一条**还没有线程**的运行中进程置成终止态，供 18 号清理启动失败半成品。
/// 已有线程或已终止都不动；调用方持 Proc 句柄并已核过世代。
#[cfg(feature = "handles")]
pub fn proc_terminate_empty(proc_id: u16, expected_gen: u32, exit_code: u32) -> Result<Option<ChildExit>, ProcError> {
    proc_finish_empty(proc_id, Some(expected_gen), exit_code).map(|(_, parent)| parent)
}

/// `discard` 与 `terminate_empty` 共用同一个 VMM 临界区，避免给 sched->memory 棘轮再加站点。
#[inline(always)]
fn proc_finish_empty(
    proc_id: u16,
    expected_gen: Option<u32>,
    exit_code: u32,
) -> Result<(Option<(u16, u64, usize)>, Option<ChildExit>), ProcError> {
    let cleaned = mm::with_vmm_lock(|| {
        let s = st();
        let p = s.procs.get_mut(proc_id as usize).ok_or(ProcError::NoSuchProc)?;
        if !alive_flag(&p.used) {
            return Err(ProcError::NoSuchProc);
        }
        if let Some(gen) = expected_gen {
            if p.gen != gen {
                return Err(ProcError::NoSuchProc);
            }
            if p.signal.load(Ordering::Acquire) & SIG_TERMINATED != 0 {
                return Ok((None, None));
            }
            if p.threads.load(Ordering::Acquire) != 0 {
                return Err(ProcError::Denied);
            }
            let ppid = p.parent_pid.load(Ordering::Relaxed);
            let pgen = p.parent_gen.load(Ordering::Relaxed);
            p.signal.store(SIG_TERMINATED | (exit_code & !SIG_TERMINATED), Ordering::Release);
            let parent = if ppid != NO_PROC && pgen != 0 {
                Some(ChildExit {
                    parent_pid: ppid,
                    parent_gen: pgen,
                    child_pid: proc_id,
                    exit_code,
                    dumped: false,
                })
            } else {
                None
            };
            return Ok((None, parent));
        }
        if p.threads.load(Ordering::Acquire) != 0
            || p.signal.load(Ordering::Acquire) != SIG_RUNNING
        {
            return Err(ProcError::Denied);
        }
        let job = p.job;
        let aspace = p.aspace;
        // **gen 必须活过销毁**（P5c-3a 修的那条 ABA）：整项写回 EMPTY 会把 gen 复位成 0，
        // 下一次 create 又变 1 ⇒ 旧句柄的 `(slot, gen)` 重新匹配上。
        let gen = p.gen;
        // ADR-903：cwd 池槽随进程记录一起归还。
        let cwd_slot = p.cwd;
        // ADR-180：fd 表要跟着进程一起还。
        //
        // **必须在锁外还**（与 `aspace_destroy` 同一纪律）：归还走 `frame_put`（PMM，rank 30），
        // 而这里持 VMM(20) ⇒ 反向嵌套 ⇒ L4。所以只把地址抄出来，放锁之后还。
        let fd_base = p.fd_table.load(Ordering::Acquire);
        let fd_bytes = p.fd_cap.load(Ordering::Acquire).saturating_mul(core::mem::size_of::<u64>());
        *p = PROC_EMPTY;
        p.gen = gen;
        cwd_slot_free(s, cwd_slot);
        if let Some(j) = s.jobs.get_mut(job as usize) {
            j.used_procs = j.used_procs.saturating_sub(1);
        }
        Ok((Some((aspace, fd_base, fd_bytes)), None))
    })?;
    Ok(cleaned)
}

// ---------------------------------------------------------------- 读数

/// 记下这个进程名下那张 AS（`process_create` 用）。槽号与世代一起存，
/// 理由同句柄：槽号复用，只有 `(slot, gen)` 才能证明"还是当初那张表"。
pub fn proc_set_aspace(proc_id: u16, slot: u16, gen: u32) -> Result<(), ProcError> {
    mm::with_vmm_lock(|| {
        let s = st();
        let p = s.procs.get_mut(proc_id as usize).ok_or(ProcError::NoSuchProc)?;
        if !alive_flag(&p.used) {
            return Err(ProcError::NoSuchProc);
        }
        if p.aspace != NO_ASPACE {
            // 一个进程只有一张 AS；重复登记是调用方的错，不静默覆盖（覆盖就漏一张表）
            return Err(ProcError::Denied);
        }
        p.aspace = slot;
        p.as_gen = gen;
        Ok(())
    })
}

/// 这个进程名下那张 AS 的 `(槽号, 世代)`；没有或进程已不在返回 None。
/// `gen` 必须与 `proc_gen` 读到的那一次一致（调用方拿 Proc 句柄里的世代来核）。
pub fn proc_aspace(proc_id: u16, gen: u32) -> Option<(u16, u32)> {
    mm::with_vmm_lock(|| {
        let s = st();
        let p = s.procs.get(proc_id as usize)?;
        if !alive_flag(&p.used) || p.gen != gen || p.aspace == NO_ASPACE {
            return None;
        }
        Some((p.aspace, p.as_gen))
    })
}

/// 读/写一个进程的 fd 表（ADR-180）。**调用方持 VMM 锁**（与 `proc_aspace` 同一前提）。
///
/// 返回 `None` = 进程不存在、已终止、或世代不符。
///
/// ## 为什么放在 `proc` 而不是 `handle`
///
/// fd 表的主人**是进程**（Linux 的 `files_struct` 挂在 `task_struct` 上）。
/// 放进 `handle` 会让 `capability` 反过来依赖 `sched`，而今天 `sched → capability`
/// 已经存在，反向再加一条会成环。所以表住在 `proc`，`handle` 只提供「fd → 句柄」
/// 的语义层（后续切片）。
#[cfg(feature = "handles")]
pub fn proc_fd_table(proc_id: u16, gen: u32) -> Option<crate::handle::FdTable> {
    // 快路径：已经分配过就按它记的容量重建视图。
    let existing = mm::with_vmm_lock(|| {
        let s = st();
        let p = s.procs.get(proc_id as usize)?;
        if !alive_flag(&p.used) || p.gen != gen {
            return None;
        }
        Some((p.fd_table.load(Ordering::Acquire), p.fd_cap.load(Ordering::Acquire)))
    })?;
    if existing.0 != 0 {
        // **容量必须从 `ProcEntry` 读**（ADR-180 未决 3）：扩容后它不再是常量。
        return Some(crate::handle::FdTable::from_ptr(existing.0, existing.1));
    }
    // 懒分配：**锁外**分（走 PMM，不能持 VMM），再锁内装。
    let base = crate::handle::FdTable::allocate().ok()?;
    let stored = mm::with_vmm_lock(|| {
        let s = st();
        let p = s.procs.get_mut(proc_id as usize)?;
        if !alive_flag(&p.used) || p.gen != gen {
            return None;
        }
        // 竞争兜底：若别的线程已经装了，用它的（把自己刚分的还回去）。
        let cur = p.fd_table.load(Ordering::Acquire);
        if cur != 0 {
            return Some((cur, p.fd_cap.load(Ordering::Acquire), true));
        }
        p.fd_table.store(base, Ordering::Release);
        p.fd_cap.store(crate::handle::FD_TABLE_INIT, Ordering::Release);
        Some((base, crate::handle::FD_TABLE_INIT, false))
    })?;
    let (use_base, use_cap, was_race) = stored;
    if was_race {
        mm::release_fd_table(base, FD_TABLE_BYTES);
    }
    Some(crate::handle::FdTable::from_ptr(use_base, use_cap))
}

/// 扩容之后把**新基址与新容量**写回 `ProcEntry`（ADR-180 未决 3）。
///
/// ## 为什么 base 也要写（实测教训）
///
/// `FdTable` 只是那块内存的一个**视图**。`grow()` 换了一张新表（新 base），
/// 但主人（`ProcEntry.fd_table`）仍然指着**旧表**。
///
/// 第一版只写回 `cap` 不写 `base`，实测 `fdgrow: 重建视图看不见扩容后的 fd`：
/// 重建的视图 base 是旧的、cap 是新的 —— 它按 128 格去读一张 64 格的旧表，
/// 读到的是旧表之后的内存（脏的）。
///
/// 返回 `false` = 进程不存在或世代不符。
#[cfg(feature = "handles")]
pub fn proc_set_fd_table(proc_id: u16, gen: u32, base: u64, cap: usize) -> bool {
    mm::with_vmm_lock(|| {
        let s = st();
        let Some(p) = s.procs.get_mut(proc_id as usize) else { return false };
        if !alive_flag(&p.used) || p.gen != gen {
            return false;
        }
        p.fd_table.store(base, Ordering::Release);
        p.fd_cap.store(cap, Ordering::Release);
        true
    })
}

/// `proc_stdio_claim` 的结果。
#[cfg(feature = "handles")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StdioClaim {
    /// 调用方是第一个：**必须**去预置，做完调 [`proc_stdio_finish`]。
    Mine,
    /// 已有别的线程在预置：调用方应让出 CPU 后重试（见 [`proc_stdio_claim`] 的循环用法）。
    Busy,
    /// 已经预置完：直接往下走。
    Done,
    /// 进程不存在 / 世代不符（旧句柄指着别人的新进程）：不认领、不预置。
    Gone,
}

/// 对 `ProcEntry::stdio_state` 的两种操作（共用 [`stdio_op`] 这一个入口）。
#[cfg(feature = "handles")]
#[derive(Clone, Copy)]
enum StdioOp {
    Claim,
    Finish,
}

/// 对状态字做一次原子操作。**不取 VMM 锁**，只碰原子字段（`used`、`stdio_state`），
/// 所以符合 `st_atomic` 的契约（与 `proc_signal`/`proc_thread_exited` 同一类）。
///
/// ## 为什么不取锁、也不校验世代（有依据，也有代价，如实记）
/// `check-module-interfaces` 的 ADR-044 棘轮按**行**数 `sched→memory` 的引用站点（环内边只许减不许增），
/// 每多一处 `mm::with_vmm_lock` 就 +1。本函数若取锁读 `gen`，会让站点数超出登记值而红。
/// `gen` 是**非原子**字段，`st_atomic` 明确"只允许碰原子字段"，所以不能在锁外读它。
///
/// 因此世代校验由**调用方契约**承担：`ensure_stdio` 的 `(pid, gen)` 来自 `current_proc()`，
/// 即**调用线程自己所在的进程**，且 `gen` 在调用前刚由 `proc_gen(pid)` 实时读出。
/// 调用线程还活着 ⇒ 该进程不可能已被 `proc_reap`（reap 只收已终止进程，终止要等所有线程退出）
/// ⇒ 槽不可能已被复用 ⇒ 校验是冗余的。
/// **代价**：本 API 不再能挡住"拿旧 `(pid, gen)` 去翻新进程的位"的误用；它只对上面那个调用方成立。
/// 返回 `None` = 槽当前未被占用（`used` 为假）；`Some(prev)` = 操作前的状态值。
#[cfg(feature = "handles")]
fn stdio_op(proc_id: u16, op: StdioOp) -> Option<u8> {
    let p = st_atomic().procs.get(proc_id as usize)?;
    if !alive_flag(&p.used) {
        return None;
    }
    Some(match op {
        StdioOp::Claim => match p.stdio_state.compare_exchange(
            STDIO_NONE,
            STDIO_BUSY,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(v) | Err(v) => v,
        },
        StdioOp::Finish => p.stdio_state.swap(STDIO_DONE, Ordering::AcqRel),
    })
}

/// 认领"预置 stdio"的资格（ADR-187）：**原子地**把状态从 `NONE` 翻成 `BUSY`。
///
/// 只有一个线程会拿到 `Mine`；其余线程看到 `Busy`（正在做）或 `Done`（做完了）。
/// 用 `compare_exchange` 而不是 load+store：两个线程同时第一次碰 stdio 时不会各建一个
/// Console 句柄（多的那个会让 `handle::live()` 多涨 1，`psys` 的收场判据会红）。
/// **预置动作本身在锁外做**（它要建句柄、分页，不能持 VMM）。
#[cfg(feature = "handles")]
pub fn proc_stdio_claim(proc_id: u16, _gen: u32) -> StdioClaim {
    match stdio_op(proc_id, StdioOp::Claim) {
        None => StdioClaim::Gone,
        Some(STDIO_NONE) => StdioClaim::Mine,
        Some(STDIO_DONE) => StdioClaim::Done,
        Some(_) => StdioClaim::Busy,
    }
}

/// 认领者预置完（成功或失败都要调）：`BUSY` → `DONE`，放行等待的线程。
///
/// **失败也置 `DONE`**：与"预置失败不阻断启动"（ADR-187）一致——没有 stdio 但能跑，
/// 好过让等待线程永远等下去。返回 `false` = 进程已不在（预置期间被收了），无害。
#[cfg(feature = "handles")]
pub fn proc_stdio_finish(proc_id: u16, _gen: u32) -> bool {
    stdio_op(proc_id, StdioOp::Finish).is_some()
}

/// 读进程的 signal。0=还在跑，bit31=已终止（低 31 位=退出码）。
/// `NO_PROC` 与空槽一律读成"已终止、码 0"：调用方是等待方，读到"永不终止"会空转到超时。
pub fn proc_signal(proc_id: u16) -> u32 {
    if proc_id == NO_PROC {
        return SIG_TERMINATED;
    }
    let s = st_atomic();
    match s.procs.get(proc_id as usize) {
        Some(p) if alive_flag(&p.used) => p.signal.load(Ordering::Acquire),
        _ => SIG_TERMINATED,
    }
}

/// 进程是否已终止（僵尸态也算——记录还在，退出码还读得到）。
pub fn proc_is_terminated(proc_id: u16) -> bool {
    proc_signal(proc_id) & SIG_TERMINATED != 0
}

/// 退出码（低 31 位）。
pub fn proc_exit_code(proc_id: u16) -> u32 {
    proc_signal(proc_id) & !SIG_TERMINATED
}

/// ADR-879：读进程父 pid（Core `NT_PRPSINFO.pr_ppid` / `prstatus.pr_ppid`）；槽不存在或无父返回 `NO_PROC`。
pub fn parent_pid_of(proc_id: u16) -> u16 {
    if proc_id == NO_PROC {
        return NO_PROC;
    }
    let s = st_atomic();
    match s.procs.get(usize::from(proc_id)) {
        Some(p) if alive_flag(&p.used) => p.parent_pid.load(Ordering::Relaxed),
        _ => NO_PROC,
    }
}

/// 收尾扫描与额度读数用：占着的进程槽数 + 首个槽号（`u16::MAX` = 一个都没有）。
/// 含僵尸——僵尸的记录还没交出去，本来就该被点名。不取锁：见模块头的第三条分界。
/// 这个 Job 槽**当前这次使用**的世代号（不存在返回 None）。
/// 与 `job_create` 的返回值配对用：句柄要存 `(slot, gen)`。
/// 取 VMM 只读一个数；跨 CPU 的"读到的 gen 已经过期"只会让发出去的句柄一落地就 `NoSuch`
/// （fail-closed），不会把别人的 Job 错认成自己的。
pub fn job_gen(job: u16) -> Option<u32> {
    mm::with_vmm_lock(|| {
        let s = st();
        let e = s.jobs.get(job as usize)?;
        if alive_flag(&e.used) { Some(e.gen) } else { None }
    })
}

/// 进程版的 `job_gen`。
pub fn proc_gen(proc_id: u16) -> Option<u32> {
    mm::with_vmm_lock(|| {
        let s = st();
        let e = s.procs.get(proc_id as usize)?;
        if alive_flag(&e.used) { Some(e.gen) } else { None }
    })
}

/// `(槽号, 世代)` 两者都对才算活着（句柄使用前的活性判据）。
pub fn job_live(job: u16, gen: u32) -> bool {
    job_gen(job) == Some(gen)
}

/// 进程版的 `job_live`。
pub fn proc_live(proc_id: u16, gen: u32) -> bool {
    proc_gen(proc_id) == Some(gen)
}

pub fn proc_residual() -> (usize, u16) {
    let mut n = 0usize;
    let mut first = u16::MAX;
    for (i, p) in st_atomic().procs.iter().enumerate() {
        if alive_flag(&p.used) {
            n += 1;
            if first == u16::MAX {
                first = i as u16;
            }
        }
    }
    (n, first)
}

/// 同上，Job 表。
pub fn job_residual() -> (usize, u16) {
    let mut n = 0usize;
    let mut first = u16::MAX;
    for (i, j) in st_atomic().jobs.iter().enumerate() {
        if alive_flag(&j.used) {
            n += 1;
            if first == u16::MAX {
                first = i as u16;
            }
        }
    }
    (n, first)
}

/// 一个 Job 名下还占着的进程数（额度可见性；额度格与收尾格都读它）。
pub fn job_used_procs(job: u16) -> Option<u32> {
    mm::with_vmm_lock(|| {
        let j = st().jobs.get(job as usize)?;
        if !alive_flag(&j.used) {
            return None;
        }
        Some(j.used_procs)
    })
}

/// 给 Job 记 `n` 页用量；超上限就拒（**不记**）。调用方在映射成功之后调它，
/// 拒了就要把那份映射丢掉（14 号那条路自己 drop，不进资源袋）。
pub fn job_charge_pages(job: u16, n: u64) -> Result<(), ProcError> {
    mm::with_vmm_lock(|| {
        let s = st();
        let j = s.jobs.get_mut(job as usize).ok_or(ProcError::NoSuchJob)?;
        if !alive_flag(&j.used) {
            return Err(ProcError::NoSuchJob);
        }
        if j.used_pages.saturating_add(n) > j.max_pages {
            return Err(ProcError::QuotaPages);
        }
        j.used_pages += n;
        Ok(())
    })
}

/// 退账（映射被释放时）。**饱和减**：退多了不该把用量变成天文数字，
/// 而"退多了"本身是调用方的账错了，由判据去抓，不在这里升故障。
pub fn job_refund_pages(job: u16, n: u64) {
    let _ = mm::with_vmm_lock(|| {
        let s = st();
        if let Some(j) = s.jobs.get_mut(job as usize) {
            if alive_flag(&j.used) {
                j.used_pages = j.used_pages.saturating_sub(n);
            }
        }
    });
}

/// 当前已记账的页数（判据用）。Job 不在返回 None。
pub fn job_used_pages(job: u16) -> Option<u64> {
    mm::with_vmm_lock(|| {
        let j = st().jobs.get(job as usize)?;
        if !alive_flag(&j.used) {
            return None;
        }
        Some(j.used_pages)
    })
}

/// 这张 AS 属于哪个 Job（扫 4 格进程表认 `aspace` 槽号）。找不到返回 None——
/// 内核自己的 AS、用例自建的 AS 都不属于任何 Job，那些映射本来就不记账。
/// **认的是槽号而不是世代**：调用方（释放路径）手里只有 `AspaceMapping::as_slot()`，
/// 而槽号复用之后旧映射早该被丢掉了（ADR-074 的契约顺序），所以这里不会退错账；
/// 真出现"AS 已销毁但映射还在"的反序，`job_of_aspace` 返回 None ⇒ 不退 ⇒ 用量偏高，
/// 那是**保守方向**（额度只会更紧，不会放宽），由收场判据去抓。
pub fn job_of_aspace(as_slot: u16) -> Option<u16> {
    mm::with_vmm_lock(|| {
        let s = st();
        s.procs.iter().find(|p| alive_flag(&p.used) && p.aspace == as_slot).map(|p| p.job)
    })
}

/// 某个进程挂在哪个 Job 上（收尸前读；`proc_reap` 会把这条记录清掉）。
/// 关闭会话的链要用它在 `proc_reap` **之前**拿到 Job 号，收尸后再 `job_destroy`
/// ——否则每关一次就漏一个 Job 槽，第三、四次重开就撞 `TreeFull`（实测：
/// `job_create 失败 TableFull` 之后按旧语义收工，看起来像"点关闭就退出"）。
pub fn job_of(proc_id: u16) -> Option<u16> {
    mm::with_vmm_lock(|| {
        let s = st();
        let p = s.procs.get(proc_id as usize)?;
        if !alive_flag(&p.used) {
            return None;
        }
        Some(p.job)
    })
}

/// 销毁一个 Job（名下进程额度必须已清零）。
pub fn job_destroy(job: u16) -> Result<(), ProcError> {
    mm::with_vmm_lock(|| {
        let s = st();
        let j = s.jobs.get_mut(job as usize).ok_or(ProcError::NoSuchJob)?;
        if !alive_flag(&j.used) {
            return Err(ProcError::NoSuchJob);
        }
        if j.used_procs != 0 {
            return Err(ProcError::Denied);
        }
        // 同 `proc_reap`/`proc_discard`：gen 活过销毁
        let gen = j.gen;
        *j = JOB_EMPTY;
        j.gen = gen;
        Ok(())
    })
}
