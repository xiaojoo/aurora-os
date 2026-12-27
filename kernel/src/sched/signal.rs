//! 信号（ADR-177 决策 1 的信号族 67/68/69）。
//!
//! ## 这一层只做三件事
//!
//! 1. **注册**：`sigaction(signo, handler, flags)` 把 handler 记进表；
//! 2. **投递**：在 ring3 返回路径上（`iretq` 之前）查「这个任务有没有待处理信号」，
//!    有就在用户栈上压一份 `TrapFrame` + 信号号，把 `rip` 改成 handler、`rsp` 改成压完之后的栈顶；
//! 3. **返回**：`sigreturn()` 从用户栈上把那份 `TrapFrame` 读回来，**整份覆盖**当前 frame，
//!    于是 `iretq` 自然回到被中断的那条指令。
//!
//! ## 为什么状态不放 `Task` 里
//!
//! `Task` 有 6 处字面量（`EMPTY_TASK` + 5 处 spawn 路径），加字段要全改，
//! 而信号是**一个任务一个位图 + 一张 handler 表**这种按任务索引的形状——
//! 与 `EXIT_CODES: [AtomicU32; MAX_TASKS_TOTAL]` 同一手法。
//! 独立成表还带来一个好处：`terminate_task` 只需要清一格，不用碰 `Task` 的构造。
//!
//! ## 表是启动期动态表（ADR-860，阶段 B 首片）
//!
//! 原先是 `.bss` 里的 4 个静态原子数组，槽数写死 `MAX_SIG_TASKS = 96`（注释自称与
//! `MAX_TASKS_TOTAL` 同数、由不存在的 `t_signal_arity` 对账），而任务槽上界是
//! `MAX_TASKS_TOTAL = 2048`：第 97 个任务起 `sigaction`/`raise` 静默失效。
//! 现在是 `init(cap, va)` 从 PMM 申请的连续清零页（`crate::dyntable::BootTable`，
//! ADR-861 起该框架提升为 crate 根环外叶模块），`cap` 由 `main.rs::stage_memory`
//! 传入 `sched::MAX_TASKS_TOTAL`——数字只有一个来源。
//! 布局是 SoA：`pending`/`active`/`mask`/`alt_flags` 四个 `cap × AtomicU32` 头，
//! 随后 `sig_flags`（`cap × NSIG × AtomicU32`，per-signal `sigaction` flags）、
//! `alt_sp`/`alt_size`（各 `cap × AtomicU64`）与 `handlers`（`cap × NSIG × AtomicU64`）；
//! 信号路径在 IRQ 上下文里跑，**引导后不再分配**。ADR-877 起支持信号嵌套与
//! `sigaltstack`：`active` 仍存当前最内层信号号，嵌套链由用户栈信号帧内嵌
//! `saved_active`/`saved_mask` 恢复；备用栈按任务保存并在 `clear_task` 清空。
//!
//! ## 今天**不做**的（如实写）
//!
//! - **信号帧压用户栈失败时的回滚**：压栈用 `copy_to_user`，失败就把信号丢掉并计数，
//!   任务继续跑。不杀任务——「投递失败」不等于「这个任务该杀」。
//! - **信号屏蔽字**：ADR-858 起在投递路径生效——`take_pending` 只在未被屏蔽的待处理位里取
//!   （`SIGKILL`/`SIGSTOP` 两位按 Linux 口径不受屏蔽字影响）；被屏蔽的信号**留在 pending**，
//!   解除屏蔽后的下一次投递再取，不是丢弃。`how` 仍只收 0（`SIG_SETMASK` 语义）。
//! - **默认动作表（ADR-869）**：`sched/sigdefault.rs` 是 Linux x86-64 1..=32 的纯策略表；
//!   `raise` 不再把所有无 handler 的信号直接丢掉——默认忽略立即消费并计 `IGNORED`，
//!   默认终止/核心转储与默认 Stop 进入 pending、由 `user::deliver` 在 ring3 返回点执行；
//!   ADR-876 起默认 Stop（19/20/21/22）真的把当前任务停进 `Blocked(STOP_TOKEN)`，
//!   默认 Continue（18）清除待处理 Stop 位并唤醒停止态目标，不再计 `DROPPED`。
//! - **`SIGKILL`/`SIGSTOP` 不可捕获**：`sigaction` 对 9/19 返回 `None`（syscall 回 `-15`），
//!   `handler_of` 对 9/19 恒为 0；ADR-870 起 18/29 号 `kill` 对有用户返回点（`user` 标志）
//!   的线程统一走 `raise(task, 9)`，并唤醒阻塞目标（`wake_blocked_task`）；无 ring3 返回点的内部
//!   内核线程保留带 id 校验的同步收槽。
//! - **`EINTR`（ADR-872）**：未屏蔽的待处理信号会唤醒阻塞目标，`WaitQueue` 的
//!   `wait_while`/`wait_while_until` 返回 `Interrupted`（`sys_event_wait` 与 pipe 读写回 `-19`）；
//!   `sleep_until`/`wait_for_proc` 醒来后由调用方查 `interrupt_pending` 决定是否回 `-19`。
//!   已屏蔽信号仍留在 pending，不打断阻塞。

use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

// ADR-861：dyntable 已提升为 crate 根环外叶模块，不再计入 sched->memory 环内站点
// （原别名注释与棘轮 265 见 ADR-860 §决策 2；实测 `use` 行不计站点，sched->memory 仍 265）。
use crate::dyntable as dt;

/// 信号号上限（含）。Linux 是 64，这里取 32：一个 `u32` 位图装得下，
/// 而今天**没有任何**调用方需要第 33 号以后的信号。
pub const NSIG: u32 = 32;

/// 子进程收工通知（ADR-873）：Linux x86-64 的 SIGCHLD=17，默认动作 Ignore。
pub const SIGCHLD: u32 = 17;

/// `sigaction` flags（ADR-877，取 Linux x86-64 数值）：只有这两个位被实现，
/// 其余位在 `sys_sigaction` 明确回 `-15`。
pub const SA_ONSTACK: u32 = 0x0800_0000;
pub const SA_NODEFER: u32 = 0x4000_0000;

/// `sigaltstack` 的 `stack_t.ss_flags`（ADR-877，Linux x86-64 数值）。
pub const SS_ONSTACK: u32 = 1;
pub const SS_DISABLE: u32 = 2;
/// 备用信号栈最小字节数（Linux x86-64 内核固定值；ADR-877 不做动态 sysconf）。
pub const MINSIGSTKSZ: u64 = 2048;

/// `siginfo_t` 的 Linux x86-64 常量（ADR-878 C9）：只收本内核真实产生的来源。
pub const SI_USER: i32 = 0;
pub const SI_KERNEL: i32 = 0x80;
pub const CLD_EXITED: i32 = 1;
pub const CLD_KILLED: i32 = 2;
pub const CLD_DUMPED: i32 = 3;
pub const SIGINFO_BYTES: usize = 128;

/// Linux x86-64 `siginfo_t` 的 128 字节值表示（ADR-878 C9）。
///
/// `raw` 按 4 字节小端字保存完整 128 字节布局：`si_signo@0`、`si_errno@4`、
/// `si_code@8`、SIGCHLD 的 `si_pid@16` / `si_uid@20` / `si_status@24`。
/// 本片只把 SIGCHLD 的真实子进程记录持久化到信号表，其余信号在投递时按
/// `SI_KERNEL` 生成；完整投递与 `ucontext_t`/`SA_SIGINFO` 留给 C11（ADR-879）。
#[derive(Clone, Copy)]
pub struct SigInfo {
    raw: [u32; SIGINFO_BYTES / 4],
}

impl SigInfo {
    pub const fn zero() -> Self {
        Self { raw: [0; SIGINFO_BYTES / 4] }
    }
    /// 非子进程信号的通用记录：`si_signo=signo`、`si_code=code`。
    pub const fn for_signal(signo: u32, code: i32) -> Self {
        let mut raw = [0u32; SIGINFO_BYTES / 4];
        raw[0] = signo;
        raw[2] = code as u32;
        Self { raw }
    }
    /// SIGCHLD 记录：退出码 `<=127` 记 `CLD_EXITED`，`128+signo` 记 `CLD_KILLED`。
    pub const fn for_child(child_pid: u16, exit_code: u32) -> Self {
        Self::for_child_exit(child_pid, exit_code, false)
    }

    /// ADR-879：`dumped=true` 且退出码属于 `128+signo` 时产生 `CLD_DUMPED`、`si_status=signo`。
    pub const fn for_child_exit(child_pid: u16, exit_code: u32, dumped: bool) -> Self {
        let mut raw = [0u32; SIGINFO_BYTES / 4];
        raw[0] = SIGCHLD;
        let is_sig = exit_code >= 128 && exit_code <= 128 + NSIG;
        let (code, status) = if dumped && is_sig {
            (CLD_DUMPED, exit_code - 128)
        } else if is_sig {
            (CLD_KILLED, exit_code - 128)
        } else {
            (CLD_EXITED, exit_code & 0xFF)
        };
        raw[2] = code as u32;
        raw[4] = child_pid as u32;
        raw[6] = status as u32;
        Self { raw }
    }
    pub fn signo(&self) -> u32 {
        self.raw[0]
    }
    pub fn code(&self) -> i32 {
        self.raw[2] as i32
    }
    pub fn child_pid(&self) -> u32 {
        self.raw[4]
    }
    pub fn child_status(&self) -> i32 {
        self.raw[6] as i32
    }
    pub fn words(&self) -> &[u32; SIGINFO_BYTES / 4] {
        &self.raw
    }
    /// 按 Linux x86-64 小端字节序列输出，供 C11 写入用户栈。
    pub fn to_bytes(&self) -> [u8; SIGINFO_BYTES] {
        let mut out = [0u8; SIGINFO_BYTES];
        let mut i = 0usize;
        while i < self.raw.len() {
            out[i * 4..i * 4 + 4].copy_from_slice(&self.raw[i].to_le_bytes());
            i += 1;
        }
        out
    }
}

/// 一次 `sigaction` 注册的 handler。`0` = 未注册（默认动作）。
///
/// 存成 `u64` 而不是函数指针：用户态地址，内核**不校验也不解引用**它——
/// 它只是被写进 `rip`。真正的校验发生在那一刻：跳到野地址 ⇒ 取指故障 ⇒ 该任务被 kill。
/// 这是刻意的：内核替用户态验地址，就要复制一份用户态的映射知识，而那份知识会漂。
type Handler = u64;

/// 每个任务一份信号状态（ADR-860：由静态表改为启动期动态表）。
///
/// 布局（容量 `cap = TASK_SLOTS`，单位字节；ADR-877 扩表）：
/// - `pending`/`active`/`mask`/`alt_flags`: 4 个 `cap × AtomicU32` 头；
/// - `sig_flags`: `cap × NSIG × AtomicU32`；
/// - `alt_sp`/`alt_size`: 各 `cap × AtomicU64`；
/// - `handlers`: `cap × NSIG × AtomicU64`。
///
/// 原来是一个 `SigState` 结构体的静态数组（pending/handlers/mask/active 内联），
/// 改成 SoA 后 `pending`/`mask` 的 CAS 循环只碰 4 字节单元，不会与 handler 槽共用缓存行。
static SIG: dt::BootTable = dt::BootTable::empty();

/// 信号表槽数（`0` = 尚未引导）。由 `init` 写入，之后只读。
static TASK_SLOTS: AtomicUsize = AtomicUsize::new(0);

/// 每个任务的 handler 区字节数：`NSIG × 8`。
const HANDLER_BYTES: usize = (NSIG as usize) * 8;
/// 每个任务的 per-signal flags 区字节数：`NSIG × 4`。
const SIGFLAG_BYTES: usize = (NSIG as usize) * 4;

/// 表布局：`(sig_flags 偏移, alt_sp 偏移, alt_size 偏移, handlers 偏移, siginfo 偏移, 总字节数)`。
///
/// 布局（`cap = TASK_SLOTS`，单位字节；ADR-878 追加每任务一个 `AtomicU64` 的
/// 打包 `siginfo` 记录，只存最近一次 SIGCHLD 的 `signo/code/pid/status`）：
/// - `pending`@0、`active`@`cap*4`、`mask`@`cap*8`、`alt_flags`@`cap*12`（4 个 u32 头）
/// - `sig_flags`: `cap × NSIG × AtomicU32` @ `cap*16`
/// - `alt_sp` / `alt_size`: 各 `cap × AtomicU64` @ `align8(cap*16 + cap*NSIG*4)`
/// - `handlers`: `cap × NSIG × AtomicU64` @ `alt_size` 之后
/// - `siginfo`: `cap × 17 × AtomicU64`（seqlock 序号 + 16 个 u64 全 128 B）@ `handlers` 之后；
///   随后依次是 `rt_flags`/`sa_mask`（各 `cap × NSIG × u32`）、`rt_rest`（`cap × NSIG × u64`）与 `rt_abi`（`cap × u32` 位图）。
fn ext_from_info(cap: usize, info_off: usize) -> Option<(usize, usize, usize, usize, usize)> {
    let info_bytes = cap.checked_mul(17 * 8)?;
    let rt_flags_off = info_off.checked_add(info_bytes)?;
    let row_u32_bytes = cap.checked_mul(SIGFLAG_BYTES)?;
    let sa_mask_off = rt_flags_off.checked_add(row_u32_bytes)?;
    let after_sm = sa_mask_off.checked_add(row_u32_bytes)?;
    let rt_rest_off = after_sm.checked_add(7)? & !7;
    let rt_abi_off = rt_rest_off.checked_add(cap.checked_mul(HANDLER_BYTES)?)?;
    let total = rt_abi_off.checked_add(cap.checked_mul(4)?)?;
    Some((rt_flags_off, sa_mask_off, rt_rest_off, rt_abi_off, total))
}

fn layout_offsets(cap: usize) -> Option<(usize, usize, usize, usize, usize, usize)> {
    if cap == 0 {
        return None;
    }
    let headers = cap.checked_mul(4 * 4)?;
    let sig_flags = cap.checked_mul(SIGFLAG_BYTES)?;
    let after_flags = headers.checked_add(sig_flags)?;
    let alt_sp_off = after_flags.checked_add(7)? & !7;
    let alt_len = cap.checked_mul(8)?;
    let alt_size_off = alt_sp_off.checked_add(alt_len)?;
    let handlers_off = alt_size_off.checked_add(alt_len)?;
    let handlers = cap.checked_mul(HANDLER_BYTES)?;
    let info_off = handlers_off.checked_add(handlers)?;
    let (_, _, _, _, total) = ext_from_info(cap, info_off)?;
    Some((headers, alt_sp_off, alt_size_off, handlers_off, info_off, total))
}

fn ext_offsets(cap: usize) -> Option<(usize, usize, usize, usize)> {
    let (_, _, _, _, info_off, _) = layout_offsets(cap)?;
    let (a, b, c, d, _) = ext_from_info(cap, info_off)?;
    Some((a, b, c, d))
}

/// 给定容量所需的表字节数；`0` 或溢出返回 `None`。
fn layout_bytes(cap: usize) -> Option<usize> {
    layout_offsets(cap).map(|x| x.5)
}

/// 给定容量的信号表所占字节数（`None` = 容量 0 或溢出）。
///
/// 调用方（`main.rs::stage_memory`）据它向 `mm::alloc_boot_contig` 申请连续页，
/// 再交给 `init`。容量到字节数的布局只在本文件算一次，不让调用方另抄一份。
pub fn table_bytes(cap: usize) -> Option<usize> {
    layout_bytes(cap)
}

/// 引导期初始化信号表（ADR-860）。
///
/// 调用方：`main.rs::stage_memory`（`cap = crate::sched::MAX_TASKS_TOTAL`，
/// `va` 是 `mm::alloc_boot_contig(table_bytes(cap).div_ceil(PAGE), min_phys)` 返回的
/// HHDM 地址；**分配在 integration 侧做**，本文件不引用 `mm`——否则会推高
/// ADR-044 的环内边 `sched->memory` 站点数）。
/// 必须在任何任务开始运行、任何信号入口被调用之前完成（单核、无读者）。
/// 返回 `false` = 容量/地址非法或重复引导，调用方走 `exit::boot_invalid`——
/// **不允许空表继续跑**：空表下每个任务都像 `task >= cap`，信号静默丢失且没有读数。
///
/// 区域归 `MOD_BOOT`、永不归还；`BootTable::adopt` 清零后才发布基址，
/// 随后 `TASK_SLOTS` 的 `Release` 让读者（`Acquire`）看到已就绪的表。
pub fn init(cap: usize, va: u64) -> bool {
    let Some(bytes) = layout_bytes(cap) else {
        return false;
    };
    if !SIG.adopt(va, bytes) {
        return false;
    }
    TASK_SLOTS.store(cap, Ordering::Release);
    // 页数只用于日志（PAGE = 4096，见 memory/mm.rs）。
    let pages = bytes.div_ceil(4096);
    crate::log_info!("signal: 动态表 槽={} 字节={} 页={} base={:#x}", cap, bytes, pages, va);
    true
}

/// 已引导的槽数（`0` = 尚未引导）。
fn slots() -> usize {
    TASK_SLOTS.load(Ordering::Acquire)
}

fn pending_at(task: usize) -> Option<&'static AtomicU32> {
    let cap = slots();
    if task >= cap {
        return None;
    }
    SIG.u32s(0, cap).get(task)
}
fn active_at(task: usize) -> Option<&'static AtomicU32> {
    let cap = slots();
    if task >= cap {
        return None;
    }
    SIG.u32s(cap * 4, cap).get(task)
}
fn mask_at(task: usize) -> Option<&'static AtomicU32> {
    let cap = slots();
    if task >= cap {
        return None;
    }
    SIG.u32s(cap * 8, cap).get(task)
}
fn alt_flags_at(task: usize) -> Option<&'static AtomicU32> {
    let cap = slots();
    if task >= cap {
        return None;
    }
    SIG.u32s(cap * 12, cap).get(task)
}
fn sig_flags_at(task: usize, idx: usize) -> Option<&'static AtomicU32> {
    let cap = slots();
    if task >= cap || idx >= NSIG as usize {
        return None;
    }
    let (off, _, _, _, _, _) = layout_offsets(cap)?;
    SIG.u32s(off, cap * NSIG as usize)
        .get(task * NSIG as usize + idx)
}
fn alt_sp_at(task: usize) -> Option<&'static AtomicU64> {
    let cap = slots();
    if task >= cap {
        return None;
    }
    let (_, off, _, _, _, _) = layout_offsets(cap)?;
    SIG.u64s(off, cap).get(task)
}
fn alt_size_at(task: usize) -> Option<&'static AtomicU64> {
    let cap = slots();
    if task >= cap {
        return None;
    }
    let (_, _, off, _, _, _) = layout_offsets(cap)?;
    SIG.u64s(off, cap).get(task)
}
fn handler_at(task: usize, idx: usize) -> Option<&'static AtomicU64> {
    let cap = slots();
    if task >= cap || idx >= NSIG as usize {
        return None;
    }
    let (_, _, _, off, _, _) = layout_offsets(cap)?;
    SIG.u64s(off, cap * NSIG as usize)
        .get(task * NSIG as usize + idx)
}
fn info_row(task: usize) -> Option<&'static [AtomicU64]> {
    let cap = slots();
    if task >= cap {
        return None;
    }
    let (_, _, _, _, off, _) = layout_offsets(cap)?;
    let start = task.checked_mul(17)?;
    SIG.u64s(off, cap.checked_mul(17)?).get(start..start + 17)
}

fn rt_flags_at(task: usize, idx: usize) -> Option<&'static AtomicU32> {
    let cap = slots();
    if task >= cap || idx >= NSIG as usize {
        return None;
    }
    let (off, _, _, _) = ext_offsets(cap)?;
    SIG.u32s(off, cap * NSIG as usize).get(task * NSIG as usize + idx)
}

fn sa_mask_at(task: usize, idx: usize) -> Option<&'static AtomicU32> {
    let cap = slots();
    if task >= cap || idx >= NSIG as usize {
        return None;
    }
    let (_, off, _, _) = ext_offsets(cap)?;
    SIG.u32s(off, cap * NSIG as usize).get(task * NSIG as usize + idx)
}

fn rt_rest_at(task: usize, idx: usize) -> Option<&'static AtomicU64> {
    let cap = slots();
    if task >= cap || idx >= NSIG as usize {
        return None;
    }
    let (_, _, off, _) = ext_offsets(cap)?;
    SIG.u64s(off, cap * NSIG as usize).get(task * NSIG as usize + idx)
}

fn rt_abi_at(task: usize) -> Option<&'static AtomicU32> {
    let cap = slots();
    if task >= cap {
        return None;
    }
    let (_, _, _, off) = ext_offsets(cap)?;
    SIG.u32s(off, cap).get(task)
}

fn set_rt_bit(task: usize, idx: usize, on: bool) {
    if let Some(b) = rt_abi_at(task) {
        let bit = 1u32 << (idx as u32 & 31);
        let mut cur = b.load(Ordering::Acquire);
        loop {
            let next = if on { cur | bit } else { cur & !bit };
            match b.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return,
                Err(v) => cur = v,
            }
        }
    }
}

fn pack_row(info: &SigInfo) -> [u64; 16] {
    let mut out = [0u64; 16];
    let mut i = 0usize;
    while i < 16 {
        out[i] = info.raw[i * 2] as u64 | ((info.raw[i * 2 + 1] as u64) << 32);
        i += 1;
    }
    out
}

fn unpack_row(words: &[u64; 16]) -> SigInfo {
    let mut raw = [0u32; SIGINFO_BYTES / 4];
    let mut i = 0usize;
    while i < 16 {
        raw[i * 2] = words[i] as u32;
        raw[i * 2 + 1] = (words[i] >> 32) as u32;
        i += 1;
    }
    SigInfo { raw }
}

/// 保存一条完整 128 B `siginfo_t`（seqlock 保护整份读写；标准信号覆盖合并）。
/// CAS 冲突或连续 32 次遇到写入中返回 false，不在自旋里无限等待。
pub fn stash_siginfo(task: usize, info: &SigInfo) -> bool {
    let Some(row) = info_row(task) else { return false };
    let words = pack_row(info);
    let mut spin = 0u32;
    let seq = loop {
        if spin >= 32 {
            return false;
        }
        spin += 1;
        let s = row[0].load(Ordering::Acquire);
        if s & 1 != 0 {
            core::hint::spin_loop();
            continue;
        }
        if row[0].compare_exchange_weak(s, s.wrapping_add(1), Ordering::AcqRel, Ordering::Acquire).is_ok() {
            break s;
        }
        core::hint::spin_loop();
    };
    let mut k = 0usize;
    while k < 16 {
        row[k + 1].store(words[k], Ordering::Relaxed);
        k += 1;
    }
    row[0].store(seq.wrapping_add(2), Ordering::Release);
    true
}

/// ADR-878：保存 SIGCHLD 的子进程身份与退出码，随后 `raise(17)` 置 pending。
pub fn stash_child_exit(task: usize, child_pid: u16, exit_code: u32) -> bool {
    stash_child_exit_ex(task, child_pid, exit_code, false)
}

/// ADR-879：子进程退出记录携带 `dumped` 标记，区分 `CLD_DUMPED` 与 `CLD_KILLED`。
pub fn stash_child_exit_ex(task: usize, child_pid: u16, exit_code: u32, dumped: bool) -> bool {
    stash_siginfo(task, &SigInfo::for_child_exit(child_pid, exit_code, dumped))
}

/// 读回该任务最近一次保存的完整 128 B `siginfo_t`；无记录或 32 次未遇稳定点返回零值。
pub fn stored_siginfo(task: usize) -> SigInfo {
    let Some(row) = info_row(task) else { return SigInfo::zero() };
    let mut attempt = 0u32;
    while attempt < 32 {
        attempt += 1;
        let s1 = row[0].load(Ordering::Acquire);
        if s1 & 1 != 0 {
            core::hint::spin_loop();
            continue;
        }
        let mut words = [0u64; 16];
        let mut k = 0usize;
        while k < 16 {
            words[k] = row[k + 1].load(Ordering::Relaxed);
            k += 1;
        }
        core::sync::atomic::fence(Ordering::Acquire);
        let s2 = row[0].load(Ordering::Relaxed);
        if s1 == s2 {
            return unpack_row(&words);
        }
        core::hint::spin_loop();
    }
    SigInfo::zero()
}

/// 取走投递前的完整 128 B `siginfo_t`：记录里的 signo 匹配就用它，否则生成通用
/// `SI_KERNEL` 记录（ADR-880：完整记录经 rt 帧 `info` 投递给用户 handler）。
pub fn take_siginfo(task: usize, signo: u32) -> SigInfo {
    let stored = stored_siginfo(task);
    if stored.signo() == signo {
        stored
    } else {
        SigInfo::for_signal(signo, SI_KERNEL)
    }
}

/// 投递计数：判据要能分辨「投递了」与「根本没走到」。
static DELIVERED: AtomicU64 = AtomicU64::new(0);
/// 投递失败/不支持的默认动作被丢弃的次数。**与投递成功分开数**：
/// 合成一个数会让「信号丢了」这件事没有证据。
static DROPPED: AtomicU64 = AtomicU64::new(0);
/// 默认忽略（CHLD/URG/WINCH 的无 handler 生成）被消费的次数（ADR-869）。
static IGNORED: AtomicU64 = AtomicU64::new(0);
/// 默认终止/核心转储动作真正执行并终止当前任务的次数（ADR-869）。
static DEFAULT_TERMINATED: AtomicU64 = AtomicU64::new(0);
/// 默认 Stop 动作真正把任务停进 `Blocked(STOP_TOKEN)` 的次数（ADR-876）。
static STOPPED: AtomicU64 = AtomicU64::new(0);
/// SIGCONT 真正清除待处理 Stop 位或唤醒停止态任务的次数（ADR-876）。
static CONTINUED: AtomicU64 = AtomicU64::new(0);
static RETURNED: AtomicU64 = AtomicU64::new(0);

pub fn delivered() -> u64 {
    DELIVERED.load(Ordering::Relaxed)
}
pub fn dropped() -> u64 {
    DROPPED.load(Ordering::Relaxed)
}
pub fn default_ignored() -> u64 {
    IGNORED.load(Ordering::Relaxed)
}
pub fn default_terminated() -> u64 {
    DEFAULT_TERMINATED.load(Ordering::Relaxed)
}
pub fn stopped() -> u64 {
    STOPPED.load(Ordering::Relaxed)
}
pub fn continued() -> u64 {
    CONTINUED.load(Ordering::Relaxed)
}
pub fn returned() -> u64 {
    RETURNED.load(Ordering::Relaxed)
}

/// 注册 handler（兼容入口，`flags = 0`）。`handler == 0` 表示「恢复默认动作」。
///
/// 返回旧 handler（0 = 之前没注册）。`signo` 越界、任务槽越界或
/// `SIGKILL`/`SIGSTOP`（不可捕获）返回 `None`。
pub fn sigaction(task: usize, signo: u32, handler: Handler) -> Option<Handler> {
    sigaction_ex(task, signo, handler, 0).map(|(old, _)| old)
}

/// ADR-877：注册 handler 并保存 per-signal flags；返回旧 `(handler, flags)`。
/// `handler == 0` 时 flags 一并清 0；flags 合法性（只允许 `SA_ONSTACK|SA_NODEFER`）
/// 由调用方（`sys_sigaction`）把关，这里按原值存但不解释高位。
pub fn sigaction_ex(
    task: usize,
    signo: u32,
    handler: Handler,
    flags: u32,
) -> Option<(Handler, u32)> {
    if signo == 0 || signo > NSIG || crate::sched::sigdefault::is_uncatchable(signo) {
        return None;
    }
    let idx = (signo - 1) as usize;
    let slot = handler_at(task, idx)?;
    let fslot = sig_flags_at(task, idx)?;
    let old_handler = slot.swap(handler, Ordering::AcqRel);
    let old_flags = fslot.swap(if handler == 0 { 0 } else { flags }, Ordering::AcqRel);
    set_rt_bit(task, idx, false);
    if let Some(rf) = rt_flags_at(task, idx) {
        rf.store(0, Ordering::Release);
    }
    Some((old_handler, old_flags))
}

/// ADR-880：101 路径使用的完整 per-signal 状态快照（供 `oldact` 序列化）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RtActionState {
    pub handler: u64,
    pub flags: u64,
    pub restorer: u64,
    pub mask: u64,
}

pub fn is_rt_abi(task: usize, signo: u32) -> bool {
    if signo == 0 || signo > NSIG {
        return false;
    }
    let Some(slot) = rt_abi_at(task) else { return false };
    (slot.load(Ordering::Acquire) & (1u32 << (signo - 1))) != 0 && handler_of(task, signo) != 0
}

pub fn rt_flags_of(task: usize, signo: u32) -> u32 {
    if signo == 0 || signo > NSIG {
        return 0;
    }
    rt_flags_at(task, (signo - 1) as usize).map(|s| s.load(Ordering::Acquire)).unwrap_or(0)
}

pub fn sa_mask_of(task: usize, signo: u32) -> u32 {
    if signo == 0 || signo > NSIG {
        return 0;
    }
    sa_mask_at(task, (signo - 1) as usize).map(|s| s.load(Ordering::Acquire) & !UNBLOCKABLE).unwrap_or(0)
}

pub fn restorer_of(task: usize, signo: u32) -> u64 {
    if signo == 0 || signo > NSIG {
        return 0;
    }
    rt_rest_at(task, (signo - 1) as usize).map(|s| s.load(Ordering::Acquire)).unwrap_or(0)
}

pub fn rt_state_of(task: usize, signo: u32) -> RtActionState {
    if signo == 0 || signo > NSIG {
        return RtActionState::default();
    }
    let idx = (signo - 1) as usize;
    let h = handler_at(task, idx).map(|s| s.load(Ordering::Acquire)).unwrap_or(0);
    if is_rt_abi(task, signo) {
        RtActionState {
            handler: h,
            flags: rt_flags_of(task, signo) as u64,
            restorer: restorer_of(task, signo),
            mask: sa_mask_of(task, signo) as u64,
        }
    } else {
        RtActionState {
            handler: h,
            flags: if h == 0 { 0 } else { flags_of(task, signo) as u64 },
            restorer: 0,
            mask: 0,
        }
    }
}

/// ADR-880：101 注册写入 rt 状态并置 `rt_abi` 位；返回旧完整状态供 `oldact`。
pub fn rt_sigaction_ex(
    task: usize,
    signo: u32,
    handler: Handler,
    flags: u32,
    restorer: u64,
    mask: u32,
) -> Option<RtActionState> {
    if signo == 0 || signo > NSIG || crate::sched::sigdefault::is_uncatchable(signo) {
        return None;
    }
    let idx = (signo - 1) as usize;
    let hslot = handler_at(task, idx)?;
    let rfslot = rt_flags_at(task, idx)?;
    let mslot = sa_mask_at(task, idx)?;
    let rslot = rt_rest_at(task, idx)?;
    let old = rt_state_of(task, signo);
    hslot.store(handler, Ordering::Release);
    rfslot.store(if handler == 0 { 0 } else { flags }, Ordering::Release);
    mslot.store(if handler == 0 { 0 } else { mask & !UNBLOCKABLE }, Ordering::Release);
    rslot.store(if handler == 0 { 0 } else { restorer }, Ordering::Release);
    if handler == 0 {
        // 恢复 DFL 时把 67 flags 区也清掉，避免留下孤儿 flags
        if let Some(fs) = sig_flags_at(task, idx) {
            fs.store(0, Ordering::Release);
        }
    }
    set_rt_bit(task, idx, handler != 0);
    Some(old)
}

/// 读一个任务已注册的 handler（0 = 没注册或该信号不可捕获）。
pub fn handler_of(task: usize, signo: u32) -> Handler {
    if signo == 0 || signo > NSIG || crate::sched::sigdefault::is_uncatchable(signo) {
        return 0;
    }
    handler_at(task, (signo - 1) as usize)
        .map(|h| h.load(Ordering::Acquire))
        .unwrap_or(0)
}

/// ADR-877：读一个任务某号信号注册时保存的 flags（无 handler/越界/不可捕获为 0）。
pub fn flags_of(task: usize, signo: u32) -> u32 {
    if signo == 0 || signo > NSIG || crate::sched::sigdefault::is_uncatchable(signo) {
        return 0;
    }
    sig_flags_at(task, (signo - 1) as usize)
        .map(|f| f.load(Ordering::Acquire))
        .unwrap_or(0)
}

/// ADR-877：读一个任务的备用信号栈配置 `(ss_sp, ss_size, flags)`。
/// 未设置/已禁用时返回 `(0, 0, SS_DISABLE)`；启用时 flags 为 0（`SS_ONSTACK`
/// 由调用方结合当前用户 rsp 计算）。
pub fn altstack_of(task: usize) -> (u64, u64, u32) {
    let Some(f) = alt_flags_at(task) else {
        return (0, 0, SS_DISABLE);
    };
    let flags = f.load(Ordering::Acquire);
    if flags & SS_DISABLE != 0 {
        return (0, 0, SS_DISABLE);
    }
    let sp = alt_sp_at(task).map(|s| s.load(Ordering::Acquire)).unwrap_or(0);
    let size = alt_size_at(task).map(|s| s.load(Ordering::Acquire)).unwrap_or(0);
    if sp == 0 || size == 0 {
        return (0, 0, SS_DISABLE);
    }
    (sp, size, 0)
}

/// ADR-877：设置/禁用任务的备用信号栈。`flags` 只看 `SS_DISABLE` 位：
/// 非禁用位（0）要求 `sp != 0 && size != 0`，否则按禁用写（清零 sp/size 与偏移）。
/// 形状/最小尺寸/溢出校验由调用方（`sys_sigaltstack`）在调用前完成。
pub fn set_altstack(task: usize, sp: u64, size: u64, flags: u32) -> bool {
    let (Some(f), Some(sp_slot), Some(size_slot)) =
        (alt_flags_at(task), alt_sp_at(task), alt_size_at(task))
    else {
        return false;
    };
    if flags & SS_DISABLE != 0 || sp == 0 || size == 0 {
        sp_slot.store(0, Ordering::Release);
        size_slot.store(0, Ordering::Release);
        f.store(SS_DISABLE, Ordering::Release);
    } else {
        sp_slot.store(sp, Ordering::Release);
        size_slot.store(size, Ordering::Release);
        f.store(0, Ordering::Release);
    }
    true
}

/// 会触发默认 Stop 的四路信号位（ADR-876）：`SIGSTOP`(19)、`SIGTSTP`(20)、
/// `SIGTTIN`(21)、`SIGTTOU`(22)。`SIGCONT` 要一次性清掉它们。
const STOP_MASK: u32 =
    (1 << (19 - 1)) | (1 << (20 - 1)) | (1 << (21 - 1)) | (1 << (22 - 1));

/// 清掉 `pending` 里所有待处理 Stop 位；返回 true = 至少清掉了一位。
fn clear_stop_pending(task: usize) -> bool {
    let Some(pending) = pending_at(task) else { return false };
    pending.fetch_and(!STOP_MASK, Ordering::AcqRel) & STOP_MASK != 0
}

/// 把信号标记成待处理。返回 `true` = 这一位之前没置过（去重）。
///
/// ADR-869 起按 `sigdefault` 表分流无 handler 的信号：
/// - `Ignore`：默认忽略，立即消费并计 `IGNORED`，不置 pending；
/// - `Terminate`/`Core`：置 pending，等 ring3 返回点由 `deliver` 执行默认终止；
/// - `Stop`：置 pending，等 ring3 返回点由 `deliver` 消费并停进 `Blocked(STOP_TOKEN)`（ADR-876）；
/// - `Continue`：默认继续立即生效——清掉待处理 Stop 位并唤醒停止态目标（ADR-876），不置 pending。
///
/// 有 handler（且非不可捕获）的信号照旧置 pending；`SIGCONT` 即使有 handler 也先执行
/// 继续语义（清 Stop 位 + 唤醒停止态），再把 18 号位挂进 pending 交给 handler。
///
/// 停止态目标只会被默认致命信号（无 handler 的 `Terminate`/`Core`，含 SIGKILL）或
/// SIGCONT 唤醒；普通可捕获信号只挂 pending，不把停止态目标误放回 `Runnable`。
pub fn raise(task: usize, signo: u32) -> bool {
    if task >= slots() || signo == 0 || signo > NSIG {
        return false;
    }
    let Some(action) = crate::sched::sigdefault::default_action(signo) else {
        return false;
    };
    let has_handler = handler_of(task, signo) != 0;
    // SIGCONT(18)：继续语义先于 handler 分流；Linux 口径下它清掉未决 Stop 位，
    // 并让停在 Blocked(STOP_TOKEN) 的目标回到 Runnable。
    if signo == 18 {
        let cleared = clear_stop_pending(task);
        let woke = crate::sched::continue_stopped(task);
        if cleared || woke {
            CONTINUED.fetch_add(1, Ordering::Relaxed);
        }
    }
    if !has_handler {
        match action {
            crate::sched::sigdefault::Action::Ignore => {
                IGNORED.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            crate::sched::sigdefault::Action::Continue => {
                // 继续语义已在上面执行；默认 Continue 不挂 pending。
                return false;
            }
            crate::sched::sigdefault::Action::Terminate
            | crate::sched::sigdefault::Action::Core
            | crate::sched::sigdefault::Action::Stop => {}
        }
    }
    let Some(pending) = pending_at(task) else { return false };
    let bit = 1u32 << (signo - 1);
    let prev = pending.fetch_or(bit, Ordering::AcqRel);
    // ADR-872：任意未屏蔽的待处理信号都要立刻唤醒阻塞目标，让等待循环返回
    // WaitError/WaitOutcome::Interrupted；ADR-870 的 SIGKILL 也走这里。
    // 被屏蔽的信号仍留在 pending，但不打断阻塞（block_current 与等待返回值同口径）。
    // ADR-876：停止态目标只接受默认致命动作的唤醒（SIGKILL/SIGTERM 等），
    // 普通可捕获信号与 Stop 只挂 pending，不能把停止的任务误放回 Runnable。
    if interrupt_pending(task) {
        let fatal_default = !has_handler
            && matches!(
                action,
                crate::sched::sigdefault::Action::Terminate
                    | crate::sched::sigdefault::Action::Core
            );
        if fatal_default || !crate::sched::is_stopped(task) {
            let _ = crate::sched::wake_blocked_task(task);
        }
    }
    prev & bit == 0
}

/// ADR-870：该任务是否挂着待处理 SIGKILL。
/// 不看屏蔽字（9 号按 `UNBLOCKABLE` 不可屏蔽），也不消费位；消费由正常
/// `take_pending` 在返回路径完成。
pub fn kill_pending(task: usize) -> bool {
    let Some(pending) = pending_at(task) else {
        return false;
    };
    pending.load(Ordering::Acquire) & UNBLOCKABLE_SIGKILL != 0
}

/// ADR-874：消费待处理 SIGKILL 位；返回 `true` = 这次真的取走了一位。
///
/// 与 `take_pending` 分开：handler-active 时 `deliver` 不能先走普通待处理队列
/// （那会把低号普通信号拿去嵌套投递），必须先单独把 9 号位原子摘掉再执行默认终止。
/// 不看屏蔽字（9 号不可屏蔽），也不碰其它待处理位。
pub fn take_kill_pending(task: usize) -> bool {
    let Some(pending) = pending_at(task) else {
        return false;
    };
    pending.fetch_and(!UNBLOCKABLE_SIGKILL, Ordering::AcqRel) & UNBLOCKABLE_SIGKILL != 0
}

/// ADR-872：该任务是否有**可投递**（未屏蔽）的待处理信号。
/// 与 `take_pending` 同一过滤口径（`UNBLOCKABLE` 两位不看屏蔽字），但只读不消费；
/// `block_current` 据此拒绝再次入睡，`WaitOps::interrupted` 据此把等待判成 `EINTR`。
pub fn interrupt_pending(task: usize) -> bool {
    let (Some(pending), Some(mask)) = (pending_at(task), mask_at(task)) else {
        return false;
    };
    let cur = pending.load(Ordering::Acquire);
    let blocked = mask.load(Ordering::Acquire) & !UNBLOCKABLE;
    (cur & !blocked) != 0
}

const UNBLOCKABLE_SIGKILL: u32 = 1 << (9 - 1);

/// `SIGKILL`(9) 与 `SIGSTOP`(19) 的位：Linux 的 `sigprocmask` 对这两位静默忽略，
/// 屏蔽字里置了也不生效。ADR-870 起 18/29 的用户线程 kill 走 `raise(9)`，
/// 投递侧这两位永远算「未被屏蔽」。
const UNBLOCKABLE: u32 = (1 << (9 - 1)) | (1 << (19 - 1));

/// 取走一个**未被屏蔽**的待处理信号（最低位优先）。返回 0 = 没有可投递的。
///
/// 屏蔽字只过滤投递，不改 `pending`：被屏蔽的位原样留着，等解除屏蔽后的下一次
/// 调用再取（ADR-858）。`UNBLOCKABLE` 两位不看屏蔽字。
pub fn take_pending(task: usize) -> u32 {
    let (Some(pending), Some(mask)) = (pending_at(task), mask_at(task)) else {
        return 0;
    };
    loop {
        let cur = pending.load(Ordering::Acquire);
        // 读一次屏蔽字：屏蔽字在本次 CAS 之后才改的竞态与「投递与改屏蔽并发」同形，
        // 下一次投递点自然会按新屏蔽字过滤。
        let blocked = mask.load(Ordering::Acquire) & !UNBLOCKABLE;
        let avail = cur & !blocked;
        if avail == 0 {
            return 0;
        }
        let bit = avail & avail.wrapping_neg(); // 可投递里最低的置位
        if pending
            .compare_exchange(cur, cur & !bit, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            // 位号 -> 信号号（bit 0 => 信号 1）
            return bit.trailing_zeros() + 1;
        }
    }
}

pub fn set_active(task: usize, signo: u32) {
    if let Some(slot) = active_at(task) {
        slot.store(signo, Ordering::Release);
    }
}
pub fn clear_active(task: usize) {
    if let Some(slot) = active_at(task) {
        slot.store(0, Ordering::Release);
    }
}
pub fn active_of(task: usize) -> u32 {
    active_at(task).map(|s| s.load(Ordering::Acquire)).unwrap_or(0)
}
/// 设置屏蔽字并返回旧值。**原样存取**（不做 SIGKILL/SIGSTOP 位清理）——
/// 清理只发生在投递侧（`UNBLOCKABLE`）；`how` 的合法性由调用方（`sys_sigmask`）把关。
pub fn set_mask(task: usize, mask: u32) -> u32 {
    mask_at(task).map(|s| s.swap(mask, Ordering::AcqRel)).unwrap_or(0)
}
/// 读一个任务的原始待处理位图（判据用；不受屏蔽字过滤）。
pub fn pending_of(task: usize) -> u32 {
    pending_at(task).map(|s| s.load(Ordering::Acquire)).unwrap_or(0)
}

/// 读屏蔽字（`t_signal_roundtrip` 的 E 格与门禁用）。
pub fn mask_of(task: usize) -> u32 {
    mask_at(task).map(|s| s.load(Ordering::Acquire)).unwrap_or(0)
}

/// 清一个任务的全部信号状态（`terminate_task` 调）。
///
/// **必须清**：槽号是复用的，不清的话下一个复用这条槽的任务会继承死者的
/// handler 与待处理位——那是 ADR-061 未决 1 那条 ABA 的同一家族。
pub fn clear_task(task: usize) {
    let cap = slots();
    if task >= cap {
        return;
    }
    if let Some(p) = pending_at(task) {
        p.store(0, Ordering::Release);
    }
    if let Some(a) = active_at(task) {
        a.store(0, Ordering::Release);
    }
    if let Some(m) = mask_at(task) {
        m.store(0, Ordering::Release);
    }
    if let Some(a) = alt_flags_at(task) {
        a.store(SS_DISABLE, Ordering::Release);
    }
    if let Some(s) = alt_sp_at(task) {
        s.store(0, Ordering::Release);
    }
    if let Some(s) = alt_size_at(task) {
        s.store(0, Ordering::Release);
    }
    if let Some(row) = info_row(task) {
        for w in row {
            w.store(0, Ordering::Release);
        }
    }
    if let Some((flags_off, _, _, _, _, _)) = layout_offsets(cap) {
        let row = task * NSIG as usize;
        for f in SIG
            .u32s(flags_off, cap * NSIG as usize)
            .iter()
            .skip(row)
            .take(NSIG as usize)
        {
            f.store(0, Ordering::Release);
        }
    }
    if let Some((_, _, _, handlers_off, _, _)) = layout_offsets(cap) {
        let row = task * NSIG as usize;
        for h in SIG
            .u64s(handlers_off, cap * NSIG as usize)
            .iter()
            .skip(row)
            .take(NSIG as usize)
        {
            h.store(0, Ordering::Release);
        }
    }
    if let Some(b) = rt_abi_at(task) {
        b.store(0, Ordering::Release);
    }
    if let Some((rtf, sm, rr, _)) = ext_offsets(cap) {
        let row = task * NSIG as usize;
        for u in SIG.u32s(rtf, cap * NSIG as usize).iter().skip(row).take(NSIG as usize) {
            u.store(0, Ordering::Release);
        }
        for u in SIG.u32s(sm, cap * NSIG as usize).iter().skip(row).take(NSIG as usize) {
            u.store(0, Ordering::Release);
        }
        for u in SIG.u64s(rr, cap * NSIG as usize).iter().skip(row).take(NSIG as usize) {
            u.store(0, Ordering::Release);
        }
    }
}

pub fn note_delivered() {
    DELIVERED.fetch_add(1, Ordering::Relaxed);
}
pub fn note_dropped() {
    DROPPED.fetch_add(1, Ordering::Relaxed);
}
pub fn note_default_ignored() {
    IGNORED.fetch_add(1, Ordering::Relaxed);
}
pub fn note_default_terminated() {
    DEFAULT_TERMINATED.fetch_add(1, Ordering::Relaxed);
}
pub fn note_stopped() {
    STOPPED.fetch_add(1, Ordering::Relaxed);
}
pub fn note_continued() {
    CONTINUED.fetch_add(1, Ordering::Relaxed);
}
pub fn note_returned() {
    RETURNED.fetch_add(1, Ordering::Relaxed);
}

/// 判据用：把各计数归零（与 `user::clear_counters` 同一手法）。
pub fn reset_counters() {
    DELIVERED.store(0, Ordering::Relaxed);
    DROPPED.store(0, Ordering::Relaxed);
    IGNORED.store(0, Ordering::Relaxed);
    DEFAULT_TERMINATED.store(0, Ordering::Relaxed);
    STOPPED.store(0, Ordering::Relaxed);
    CONTINUED.store(0, Ordering::Relaxed);
    RETURNED.store(0, Ordering::Relaxed);
}