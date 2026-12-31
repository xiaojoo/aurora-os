//! 最小内核线程 + 时钟抢占（§5.2 每 CPU 栈、§6.4 guard page、§7.2 的切换成本 P1）。
//!
//! 三条决定本文件形状的事实：
//! 1. **切换单位是 `trap::TrapFrame`**，不是"六个 callee-saved + ret"：被抢占任务的续跑点
//!    就是它压在自己栈上的那个异常帧。所以只有一个恢复原语 `context_load(frame)`（永不返回），
//!    而新任务的第一次运行**合成同一种帧**走同一条路径——少一种特例就少一处只有真机才暴露的偏差。
//! 2. **运行队列每 CPU 一份、无锁**：每条队列只由自己的 CPU 读写（`Task::on_cpu` 就是这条归属），
//!    所以不需要论证锁序。临界区一律 `save_and_cli`，IF=0 时本 CPU 的 tick 进不来，
//!    "同一个 CPU 的 ISR 抢同一把锁"构造不出来；真正的危险是跨 CPU（靠有界自旋 + 看门狗，见 `sync`）。
//!    **任务迁移还没有**：那必须引入同步，不能靠改一个字段就搬走。
//! 3. **栈底 guard page 是真的**（保留 5 页 VA，第一页永不映射）。启动上下文跑在 `mm::State`
//!    的静态数组上，它没有 guard page ⇒ 如实登记 `guarded=false`，不把别人的例外说成已满足。

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use crate::{mm};
use crate::arch::x86_64::{trap};
use crate::mm::{ModuleId, PageFlags, VirtAddr};

pub const MOD_STACK_TASK: ModuleId = ModuleId(12);
/// 用户任务的**内核栈**单独一个模块号：台账要能分开回答
/// 任务栈占了多少帧和为用户态陷入准备的栈占了多少帧（§6.7）。
pub const MOD_STACK_KUSER: ModuleId = ModuleId(15);
/// **每 CPU** 的队列容量。名字保留 `MAX_TASKS` 是因为用例都按它写；
/// 全局下标 = `cpu * MAX_TASKS + slot`，所以 BSP 的任务下标仍是 0..MAX_TASKS。
/// 6 → 8 是 M4-1 撞出来的（Done 的任务以前从不回收槽位）。加两格只是容量，
/// 不是把回收问题解掉：过程与现在的状态见 BACKLOG 的 M4 一节。
/// 8 → 9 是 W3 P3 的 Q2 裁决（2026-11-09，使用者选定）：参考 workload
/// （init + 3 子进程 × 2 线程 = 7 条线程）加 boot 上下文与兜底 idle **正好 9 格、零余量**。
/// 实测读数与三本账的代价见 ADR-071 决策 3 的补记。
///
/// **9 → 12（2026-11-20，ADR-165 决策 3）：那一题被重开了。**
/// 推翻 ADR-162/163/164 之后要三个常驻任务：USB 事件环轮询、GPU fence 等待、
/// 音频流喂样本。零余量意味着**新增一个就挤掉一个**，所以扩到 12（9 + 3）。
///
/// 注意 `MAX_TASKS_TOTAL = MAX_TASKS * MAX_CPUS`：8 核从 72 槽变 96 槽，
/// 凡按它算上界的判据（`tasks_active()`、`t_q2_workload_slots` 的回基线）都要重核。
pub const MAX_TASKS: usize = 256;
/// `Task::as_slot` 的"内核 AS"哨兵（W3 P5b，ADR-075 决策 2）。
/// **内核任务恒为它**，所以既有路径一次 CR3 都不多写（矩阵 45 行不该变的论证基础）。
pub const NO_ASPACE: u16 = 0xFFFF;
// ADR-041：VA 保留表的容量归 memory 拥有；扩槽要把 memory 的容量一起抬。
const _: () = assert!(MAX_TASKS <= crate::mm::MAX_TASKS_SUPPORTED);
/// 全系统可登记的任务数（跨所有 CPU）。用例读 `WORK[i]` / `state_of(i)` 时用的是这个空间里的全局下标。
pub const MAX_TASKS_TOTAL: usize = MAX_TASKS * crate::arch::x86_64::cpu::MAX_CPUS;
/// 内核任务栈页数。**8 页（32 KiB）不是拍的**：ADR-760 第三十一片用栈水位哨兵量到
/// 4 页栈的峰值是 15,032 字节（91.7%，余量 1,352 字节），而 `--features framebuffer`
/// 那次 `#DF(8)` 正是踩穿这条余量。32 KiB 给到约两倍余量，三档实测最深不到 75%。
const STACK_PAGES: usize = 8;
/// 用户任务的**内核栈**页数（ring3 → ring0 陷入时用那条）。
///
/// 与 `STACK_PAGES` 分开是历史遗留：`fs-open` 档的 ring3 打 22 号那条链
/// （trap 帧 → `syscall_dispatch` → `sys_file_open` → `fs_open::open` →
/// `vfs_ro::lookup`）曾实测用到 **16,760 字节**，越过当时的 4 页（16,384）——
/// 形状是「挂载读回 3 个扇区之后，在 `lookup` 的序言里 `#DF(8)` 死循环」。
/// 当时的修法只把这一条提到 8 页，并写下「不能把 `STACK_PAGES` 整体改成 8」。
///
/// **那条限制在 2026-12-14 被实测作废了**（ADR-760 第三十一片）：栈水位哨兵量到
/// 4 页栈的真实峰值是 handles 档 **15,032 / 16,384 = 91.7%**，余量只剩 1,352 字节
/// ——这才是 `--features framebuffer` 三跑一崩的土壤。而把 `STACK_PAGES` 提到 8 之后，
/// `t_q2_workload_slots` 的回基线仍然成立（`free105620->105620 va21->21`），
/// BACKLOG §335 那条「改 8 会少一格」没有再现。
///
/// 现在两者都是 8 页；`cfg` 结构保留，是为了将来 `STACK_PAGES` 若回落时
/// ring3 那条链仍有自己的余量。
#[cfg(feature = "fs-open")]
pub const USER_KSTACK_PAGES: usize = 8;
#[cfg(not(feature = "fs-open"))]
pub const USER_KSTACK_PAGES: usize = STACK_PAGES;
/// 栈水位哨兵（ADR-760 §7 第 −1 条的量测手段）。
///
/// `spawn_inner` 把整段栈页填成这个字节；任务结束、映射**还没撤**之前，从低往高找第一个
/// 不等于它的字节 —— `栈顶 − 那个地址` 就是这条栈历史上最深的一次用量。
/// 填只在建栈那一刻、扫只在撤栈那一刻，任务运行期间一个字节都不碰。
///
/// 为什么要它：`#DF` 的 `cr2` 只能反推出「最后一次踩穿了多少」，看不出一条栈平时用了几成。
/// 而 `STACK_PAGES = 4` 到底够不够，只能靠这个读数回答。
const STACK_SENTINEL: u8 = 0xA5;

/// 最近一次量到的栈用量（字节）。
static STACK_USED_LAST: AtomicUsize = AtomicUsize::new(0);
/// 迄今最高的一次栈用量，以及它属于哪个任务。
static STACK_USED_MAX: AtomicUsize = AtomicUsize::new(0);
static STACK_USED_MAX_ID: AtomicU32 = AtomicU32::new(0);
/// 被量到「整段全被写过」的次数 —— **栈满就是溢出**，崩不崩只看下面还有没有洞。
static STACK_USED_FULL: AtomicUsize = AtomicUsize::new(0);
static STACK_USED_SAMPLES: AtomicUsize = AtomicUsize::new(0);

/// 用例级栈量具：读一次"本任务栈最深到哪"，然后把**空档**重填哨兵。
///
/// 与建栈那次 `stack_fill` 的分工：那一次回答"这条栈一辈子最重用了几成"，
/// 这一次回答"**上一个用例**用了几成"。差别是实测逼出来的 —— `t_syncprobe` 报
/// `used=15032`，可它的函数体只有 45 行、最大局部变量 128 字节；那 15 KB 是它之前
/// 跑过的某个用例留下的痕迹。任务级读数回答不了"谁吃栈"。
///
/// 只填 `[lo, rsp - GAP)`：`rsp` 以上是**正在用**的帧，写它当场就炸（这也是
/// `STACK_SENTINEL` 那段注释里"运行期间一个字节都不碰"的由来；这条缝只开在
/// `rsp - GAP` 以下，是确定的空档）。`GAP` 取 512 字节，够本函数自己的帧加调用者余量。
/// 填完 `stack_used` 会在 `rsp - GAP` 处撞到旧数据，读到的正好是"当前深度 + GAP"，
/// 也就是**这个用例期间**的最深值。
///
/// 返回 `(used, cap)`；栈还没装上（`kstack_lo == 0`）时返回 None。
///
/// `cpu` 由调用方给：`sched -> arch` 是一条记账棘轮（只许减不许增），
/// 为一次自报 CPU 号去碰它不值得 —— 调用方本来就站在 `main`，那条边不受限。
pub fn stack_case_mark(cpu: usize) -> Option<(usize, usize)> {
    let me = current_of(cpu);
    let mslot = slot_of(me);
    let (lo, hi, tid, filled) = {
        let s = rq(cpu);
        let t = &s.tasks[mslot];
        if t.kstack_lo == 0 || t.kstack_hi <= t.kstack_lo {
            return None;
        }
        (t.kstack_lo, t.kstack_hi, t.id, t.filled)
    };
    let rsp: u64;
    // SAFETY: 只把栈指针读进通用寄存器，不访存、不改控制流、不动标志位
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags));
    }
    const GAP: u64 = 512;
    // 这条栈有没有基线？**没有就先建，并且这一次报不出数。**
    // 判据是 `Task::filled`，不是"读低端 64 字节看是不是 0xA5"（片 30 的权宜做法）。
    // 片 30 那个探针在第四十片被换掉：内存内容只能证明"填过"，证明不了"没填过"——
    // 一段碰巧全是 0xA5 的旧数据会被误判，被踩穿到底的栈又会被误判成"没基线"，
    // 从而漏掉最严重的那一次。字段两个方向都成立。
    if rsp <= lo + GAP {
        return None;
    }
    if !filled {
        stack_fill(lo, rsp - GAP);
        {
            let mut s = rq(cpu);
            s.tasks[mslot].filled = true;
        }
        return None;
    }
    let used = stack_used(lo, hi);
    fold_watermark(tid, used, (hi - lo) as usize);
    stack_fill(lo, rsp - GAP);
    Some((used, (hi - lo) as usize))
}

/// 当前 `rsp` 距本任务栈底多少字节。
///
/// 诊断用（ADR-760 第三十三片）：**不填哨兵、不动任何状态**，只回答"此刻站在多深"。
/// 与 `stack_case_mark` 的区别是它不重置基线，所以可以在一次调用里连打几个点，
/// 用相邻两次的差看"这一段吃了多少"。没有独立栈（`kstack_lo == 0`）时返回 None。
pub fn stack_depth(cpu: usize) -> Option<usize> {
    let me = current_of(cpu);
    let mslot = slot_of(me);
    let lo = {
        let s = rq(cpu);
        s.tasks[mslot].kstack_lo
    };
    if lo == 0 {
        return None;
    }
    let rsp: u64;
    // SAFETY: 只把栈指针读进通用寄存器，不访存、不改控制流、不动标志位
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags));
    }
    Some((rsp.wrapping_sub(lo)) as usize)
}

/// `(rsp, 栈底)` 的原始值。诊断用：当"距栈底多少"这个数看着不可信时，
/// 只有把两个绝对值都摆出来才能判断"是栈真的走深了"还是"栈底记错了"。
pub fn stack_where(cpu: usize) -> Option<(u64, u64)> {
    let me = current_of(cpu);
    let mslot = slot_of(me);
    let lo = {
        let s = rq(cpu);
        s.tasks[mslot].kstack_lo
    };
    if lo == 0 {
        return None;
    }
    let rsp: u64;
    // SAFETY: 只把栈指针读进通用寄存器，不访存、不改控制流、不动标志位
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags));
    }
    Some((rsp, lo))
}

/// 到此刻为止**这一轮**踩到的最低点（距栈底字节数）。不重填哨兵。
///
/// 与 `stack_depth` 一起用：`depth` 是"现在站在哪"，`low` 是"到现在为止最深到过哪"。
/// 两者之差就是"刚刚返回的那一段在内部最深又往下挖了多少"——想知道
/// "哪个调用吃了 42 KB"必须有这个差，因为探针只能打在调用的前后，打不进中间。
pub fn stack_case_low(cpu: usize) -> Option<usize> {
    let me = current_of(cpu);
    let mslot = slot_of(me);
    let (lo, hi) = {
        let s = rq(cpu);
        let t = &s.tasks[mslot];
        if t.kstack_lo == 0 || t.kstack_hi <= t.kstack_lo {
            return None;
        }
        (t.kstack_lo, t.kstack_hi)
    };
    Some(stack_used(lo, hi))
}

/// `(最近, 最高, 最高那次的任务 id, 全满次数, 样本数)`。
pub fn stack_watermarks() -> (usize, usize, u32, usize, usize) {
    (
        STACK_USED_LAST.load(Ordering::Relaxed),
        STACK_USED_MAX.load(Ordering::Relaxed),
        STACK_USED_MAX_ID.load(Ordering::Relaxed),
        STACK_USED_FULL.load(Ordering::Relaxed),
        STACK_USED_SAMPLES.load(Ordering::Relaxed),
    )
}

/// 把一次读数并进水位（ADR-760 第三十九片）。
///
/// 两处共用：`reap_slot`（已结束的任务）与 `stack_case_mark`（逐用例的启动上下文）。
/// **口径只能有一份。** 第三十六片那行读数只覆盖"被回收的任务"，于是 `最深=8968`
/// 把启动上下文自己的 29,920 整个漏掉 —— 少报 3.3 倍，而读的人只会得出"栈很宽裕"。
/// 数字由一个函数写，才不会有第二套定义。
fn fold_watermark(tid: u32, used: usize, cap: usize) {
    STACK_USED_LAST.store(used, Ordering::Relaxed);
    STACK_USED_SAMPLES.fetch_add(1, Ordering::Relaxed);
    if used >= cap {
        STACK_USED_FULL.fetch_add(1, Ordering::Relaxed);
    }
    if used > STACK_USED_MAX.fetch_max(used, Ordering::Relaxed) {
        STACK_USED_MAX_ID.store(tid, Ordering::Relaxed);
    }
}

/// 末日读数之前，把**仍在场**的那条栈也量一次（ADR-760 第三十九片）。
///
/// `reap_slot` 只在任务结束那一刻采一次，于是从没结束过的任务 —— 启动上下文、
/// 每个 CPU 的 idle —— 永远不在样本里。本函数只量本 CPU 的当前任务，返回
/// `(已覆盖, 未覆盖)`：`未覆盖` 是其余仍牵着栈的槽位（今天就是每个 CPU 的 idle）。
///
/// 覆盖判据是 `Task::filled`：填过的才量，没填过的计入"未覆盖"。
/// 启动上下文由 108 次 `stack_case_mark` 建过基线、并在每次 `init_boot_task` 里
/// 被显式带过来（第四十片）；刚 spawn 的任务在 `mm::map` 之后立刻整段填过。
/// idle 栈从不填哨兵 —— 量出来要么 0 要么旧数据，所以**不量、只报**。
pub fn stack_sample_resident(cpu: usize) -> (usize, usize) {
    let me = current_of(cpu);
    let mslot = slot_of(me);
    let mut uncovered = 0usize;
    let (lo, hi, tid, filled) = {
        let s = rq(cpu);
        let t = &s.tasks[mslot];
        for (i, x) in s.tasks.iter().enumerate() {
            if i != mslot && x.kstack_lo != 0 && x.kstack_hi > x.kstack_lo {
                uncovered += 1;
            }
        }
        (t.kstack_lo, t.kstack_hi, t.id, t.filled)
    };
    if lo == 0 || hi <= lo || !filled {
        return (0, uncovered);
    }
    let used = stack_used(lo, hi);
    fold_watermark(tid, used, (hi - lo) as usize);
    (1, uncovered)
}

/// 把一段刚映射的栈页填满哨兵。长度取 `hi - lo`，与 `stack_used` 同一个口径
/// （`spawn_inner` 传的是刚算好的 `map_lo` 与 `stack_hi`，不另算一遍页数）。
///
/// 这是**临时量测代码**（ADR-760 §7 第 −1 条），不是产品路径的类型。所以不为它造一个
/// 承载不变量的新类型，只把「唯一调用点在 `spawn_inner`、紧接 `mm::map` 之后」写在文档里，
/// 并与 `stack_used` 一起在 `STACK_PAGES` 定稿后删除。
///
/// # 调用前提（由 `spawn_inner` 保证）
/// `lo` 是刚 `alloc_va_range` + `mm::map` 出来的这段栈的起点，`STACK_PAGES` 页全部可写，
/// 且此刻没有任何别人持有它。
fn stack_fill(lo: u64, hi: u64) {
    let n = (hi - lo) as usize;
    // SAFETY: 见上面的调用前提 —— 本文件只有 `spawn_inner` 与 `spawn_user_inner` 两处调用它。
    unsafe { core::ptr::write_bytes(lo as *mut u8, STACK_SENTINEL, n) };
}

/// 这条栈历史上最深的一次用量（字节）；整段没被碰过返回 0。
///
/// # 调用前提（由 `release_owned_checked` 保证）
/// `[lo, hi)` 是这个**已经结束**的任务独占的栈，映射尚未撤（句柄还在 `bag` 里）。
fn stack_used(lo: u64, hi: u64) -> usize {
    let n = (hi - lo) as usize;
    // SAFETY: 见上面的调用前提 —— 本文件只有 `release_owned_checked` 一处调用它。
    let s = unsafe { core::slice::from_raw_parts(lo as *const u8, n) };
    match s.iter().position(|&b| b != STACK_SENTINEL) {
        Some(i) => n - i,
        None => 0,
    }
}

/// 用户任务内核栈的 VA 跨度（含栈底 guard 页）。
const USER_STACK_VA_PAGES: usize = USER_KSTACK_PAGES + 1;
/// +1 = 栈底 guard 页（永不映射）
const STACK_VA_PAGES: usize = STACK_PAGES + 1;

/// (CPU 槽位, 队列内下标) -> 全局任务下标。
#[inline]
pub const fn gidx(cpu: usize, slot: usize) -> usize {
    cpu * MAX_TASKS + slot
}
/// 全局任务下标属于哪个 CPU。
#[inline]
pub const fn cpu_of(i: usize) -> usize {
    i / MAX_TASKS
}
/// 全局任务下标在本 CPU 队列里的位置。
#[inline]
pub const fn slot_of(i: usize) -> usize {
    i % MAX_TASKS
}

/// 本模块内的等待 token 简写（ADR-870）：避免重复写 `crate::sync::WaitToken`，
/// 同时让 sched->sync 的环内棘轮站点数保持不增。
type WaitTok = crate::sync::WaitToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Free,
    Runnable,
    Running,
    Done,
    /// 阻塞在某个等待队列上（ADR-053，P4a）。**不是**"可运行"：
    /// `pick_next` 与 `tasks_active` 的 `Runnable | Running` 过滤天然把它排除，
    /// `reap` 也跳过它（它还活着、还持有资源）。唤醒由 `wake_task` 按世代号转移。
    Blocked(WaitTok),
}

pub struct Task {
    pub id: u32,
    /// 续跑点：一个 `TrapFrame` 的**低地址端**（cr2 那一格）。0 = 还没被保存过。
    pub frame: u64,
    /// **异常帧所在的那条栈**的区间。内核任务里它等于任务栈；
    /// 用户任务里它是这个任务自己的**内核栈**（ring3→ring0 硬件按 `TSS.rsp0` 切过去，
    /// 帧落在那边，不在用户栈上）。`preempt_point` 的"帧在不在这条栈上"检查读的就是这两格。
    pub kstack_lo: u64,
    pub kstack_hi: u64,
    /// 换入本任务时要装进 `TSS.rsp0` 的值（用户任务才有意义；内核任务用不到但可以同值）。
    pub kstack_top: u64,
    /// 任务**自己**的栈（用户任务 = ring3 的 rsp；内核任务 = 同 kstack）。
    pub stack_lo: u64,
    pub stack_hi: u64,
    pub guarded: bool,
    /// 这条栈填过哨兵没有（ADR-760 第四十片）。
    ///
    /// 以前这件事靠"读低端 64 字节看是不是 0xA5"来猜（片 30 的权宜）：内存内容只能
    /// 证明"填过"，证明不了"没填过" —— 一段碰巧全是 0xA5 的旧数据会被误判，而一段
    /// 被踩穿到底的栈会被误判成"没基线"、从而漏掉最严重的那一次。字段两个方向都成立。
    ///
    /// **关于这条栈的历史，必须跟着栈走，不能跟着"重新登记"走**：`init_boot_task`
    /// 被 78 处用例调用，每次都整体覆盖 slot 0，所以它显式把这一格带过来。
    pub filled: bool,
    pub state: TaskState,
    /// 是不是用户态任务（决定换入时要不要装 rsp0，也决定故障该杀还是该停机）。
    pub user: bool,
    /// **ADR-346**：这个用户任务的 XSAVE 区（物理地址 + 页数）。
    ///
    /// `pa == 0` 表示没有（内核任务一律为 0）。**缓冲不嵌在这里**（ADR-346 约束 4）：
    /// `Task` 常驻 256 份，每份多几千字节会把常驻体积推高一个量级。
    pub xsave_pa: u64,
    /// XSAVE 区占几页（归还时用）。
    pub xsave_pages: u16,
    /// **设计上就不退出的常驻工人**：每 CPU 的启动/空闲上下文（slot 0）、BSP 的兜底 idle、
    /// AP 队列里的工人。收尾判据只豁免这一份名单里的内核任务，其余还 `Runnable` 的
    /// 内核工人一律点名（关掉 ADR-050 未决 1 的另一半、ADR-061 未决 3）。
    ///
    /// 取值只有五个来源，就是下面五个 `Task` 字面量；`terminate_task` 释放槽位时清掉，
    /// 所以"槽位被复用"不会把常驻身份带给下一个任务（ADR-061 未决 1 的 ABA 同一条线）。
    pub resident: bool,
    /// **这个任务还没跑过第一行**（§481）。
    ///
    /// 用来判断「换入它时要不要强制开中断窗口」：`spawn` 合成的帧 `rflags=0x2`（IF=0），
    /// 而首次运行没有「中断帧把 IF 装回来」那一步 ⇒ 不自旋等门的任务也会带 IF=0 跑，
    /// 自旋等门的任务则永远等不到 tick（实测 `q2_worker` 撞的就是这个）。
    ///
    /// 首次换入后由 `preempt_point` 保存现场时清掉（那一刻起它有了真实中断帧）。
    pub never_ran: bool,
    /// **内核侧握手的「保持」**（ADR-754）。
    ///
    /// 为真时 `reap` **不许收这一格**，即使它已经 `Done`/`Free` 且袋里还有映射：
    /// 用例要在探针退出之后读它的 `.slots`，而读槽是几行普通内核代码，没法把「用户态
    /// 别退出」这件事做对。ADR-751 用「用户侧有界自旋」实现同一目的，代价是
    /// fault 档里那个自旋撞 120s 超时（四条负样本全 HANG）；本字段把等待移到内核：
    /// 谁保持、保持到什么时候，全由用例（内核侧）决定，用户程序写完全部槽就正常退出。
    ///
    /// 为什么不复用 `release_depth`：那个字段的语义是「有一笔释放正在飞行中」，
    /// `terminate_task` 看到它会置 `termination_pending` 并返回 false，保持方还得
    /// 替它把终止补完；两种语义混在一个字段里会做出「谁欠谁一次终止」的糊涂账。
    /// 也不复用 `resident`：那是常驻名单，`reap` 根本不看它（ADR-061/726 已否决）。
    ///
    /// 释放点只有两个：用例显式 `release_task`，或 `terminate_task` 收槽时清掉
    /// （抛下不放的用例最多让这一格多活一条用例，不会把槽永久钉死）。
    pub held: bool,
    /// 所属进程槽号（`proc::NO_PROC` = 无进程/内核任务）。W3 P3（ADR-073）。
    /// 收工出口据此置 signal + 减线程计数；收尾判据据此判"用例造的进程线程必须清零"。
    pub proc_id: u16,
    /// 这个任务跑在哪个地址空间里（`NO_ASPACE` = 内核那份）。W3 P5b（ADR-075 决策 2）。
    pub as_slot: u16,
    /// 这个任务持有的凭据 id（ADR-150）。`None` = 内核任务 / 还没授凭据。
    /// **不存 `Cred` 本体**：凭据是对象（可授受、可销毁），任务只存引用。
    #[cfg(feature = "handles")]
    pub cred: Option<crate::cred::CredId>,
    /// 登记时缓存下来的根表物理地址（0 = 内核 AS）。**换人时只比较它，不查表**：
    /// 查表要取 VMM，而换人点 IF=0，持 VMM 等别的 CPU 回执会把两边绑死（ADR-047 决策 2）。
    pub as_pml4: u64,
    /// **属于哪个 CPU 的队列**（`cpu` 模块的槽位号）。
    ///
    /// 为什么要把"在哪个 CPU 上"从 `state` 里分出来：M3a 那次挂死就是两者共用一个字段造成的——
    /// 任务自己标了 `Done`（=可被调度掉），但抢占判据去问 `state == Running`，
    /// 于是它永远不被换下、等 CPU 的任务永远回不来。`state` 说"能不能被调度"，
    /// `on_cpu` 说"归哪个 CPU 调度"，两件事各自一个字段，`pick_next` 只在本队列里选。
    /// 低 3 位是 CPU 队列号，bit3 是持袋终止待办，高 4 位是释放深度。
    /// 打包进既有字节是为了不改变 `Task` / `RunQueue` 布局。
    pub on_cpu: u8,
    pub runs: u64,
    /// 最后一次被换下 CPU 的时刻，用来算"它被晾了多久"
    pub left_tsc: u64,
    /// ADR-829：换入时刻（`preempt_point` 换入分支与 `runs += 1` 同处写 `t0`）。
    /// 0 = 尚未被换入过（开机第一段/从未运行）。纯记账，不参与调度决定。
    pub switch_tsc: u64,
    /// ADR-829：累计在 CPU 上的 TSC 周期（换出分支按 `t0 - switch_tsc` 累加）。
    /// 与 `switch_tsc` 一起供 `task_cpu_cycles` 读快照；不改任何调度语义。
    pub busy_tsc: u64,
    /// **这个任务名下的映射**（它的内核栈，以及从容器装进来的用户页与用户栈）。
    ///
    /// 为什么要让任务自己拿着，而不是"分配了就当内核的"：§6.3 R13 说解映射与归还
    /// 物理页由映射的主人负责。此前 `spawn` / `user::load` 一律
    /// `core::mem::forget(m)` —— 那是**故意不还**，代价就是任务结束之后
    /// 槽位、页框和 VA 保留全部有去无回（M4-1/M4-2 的实测：Done 的任务永久占着
    /// run queue 的一格，`MAX_TASKS` 从 6 提到 8 只是让用例的绿不再靠"谁先跑"）。
    /// 现在主人是任务本身：结束（自己 `SYS_EXIT` 或被旁观者 `terminate_task`）之后
    /// 由**下一个不是它**的上下文在抢占点释放。
    pub owned: OwnedSet,
}

impl Task {
    fn cpu(&self) -> usize {
        (self.on_cpu & 0b0000_0111) as usize
    }

    fn release_depth(&self) -> u8 {
        self.on_cpu >> 4
    }

    fn add_release_depth(&mut self) {
        self.on_cpu = self.on_cpu.saturating_add(0x10);
    }

    fn sub_release_depth(&mut self) {
        if self.release_depth() != 0 {
            self.on_cpu -= 0x10;
        }
    }

    fn request_termination(&mut self) {
        self.on_cpu |= 0b0000_1000;
    }

    fn take_termination_pending(&mut self) -> bool {
        let pending = self.on_cpu & 0b0000_1000 != 0;
        self.on_cpu &= !0b0000_1000;
        pending
    }
}

/// 一个任务能持有的映射数上限。**定长而不是 `Vec`**：任务结构住在 per-CPU 静态数组里，
/// 而 `heap::LARGE_MAX = 2048` 会把"按段开缓冲"的写法当场打死（ADR-026）。
/// 超了就明确失败，不静默丢——丢一次就是一批页框永久漏掉，而台账不会告诉你。
/// 现在数的是**块**而不是页（`user::load` 按段贪心切 2 的幂）。
///
/// **8 → 16（ADR-131，A3 切片）**：8 是按"**一份**镜像"量出来的（§10.7 的 6/8 与
/// 余量 ≥ 2，BACKLOG R33）。A3 的外部命令在执行期同时持有**两份**镜像的映射——
/// 自己的（装载器所在进程，约 5 条）＋ 要启动的子进程的（`14` 号逐段铺进子 AS，
/// 约 4 条），按 8 定长必满：`own_current` 满了会**先放 RUNQ 再 drop**（ADR-047 决策 2），
/// 而 `AsMap` 的 Drop 要取 VMM——所以那条路只能明确拒绝，表现为 14 号回 -6
/// （2026-11-17 实测：execprobe 映射 hello 第 3 段时 -6，`map_shared` 一次都没失败）。
/// 子进程启动时 `adopt_asmaps`（16 号）会把子 AS 的那些项整批搬给子线程，父的袋子随即回落，
/// 所以这里只需要"两份镜像 + 余量"，不需要按子进程数线性增长。
/// 每条约 `size_of(OwnedItem)`（`AspaceMapping` 的 `frames[16]` 为主），16 条约 3 KiB/任务，
/// 在 per-CPU 静态任务数组上可接受。
pub const MAX_OWNED: usize = 48;

/// 一组"任务名下的拥有项"（ADR-067 决策 2）。计数的仍是**条**——ADR-027 的计数规则、
/// `owned_of` 与"回基线"判据全部不变，只是元素从单一 `Mapping` 变成两臂枚举。
pub enum OwnedItem {
    Map(mm::Mapping),
    /// 惰性区间只挂**柄**：区间本体住 mm 的 LAZY 表（VMM 纪律），
    /// 这样 #PF 修复路径不必为了碰 owned 去取 RUNQ(8)（§136 教训）。
    Lazy(mm::LazyHandle),
    /// 往 AS 铺的共享映射（ADR-074）：Drop 清叶子 + shootdown + 还帧参考 + 放手 VA 保留。
    /// 与 `Map` 的差别是它**不拥有帧**（帧的主人是 VMO），所以还的是参考而不是所有权。
    AsMap(mm::AspaceMapping),
}

pub struct OwnedSet {
    items: [Option<OwnedItem>; MAX_OWNED],
    n: AtomicUsize,
}

/// `n` 的最高位专用于"已有回收者认领整袋"标记：`count()` 必须掩掉它。
/// ADR-899 资源袋子子 ADR：释放路径按小批次锁外 Drop，不再在栈上开整袋副本。
const OWNED_DRAIN_BIT: usize = 1usize << (usize::BITS - 1);

impl OwnedSet {
    /// `const fn` 是硬要求：它要进 `EMPTY_TASK` 这个静态初值。
    pub const fn new() -> Self {
        // 命名常量做 repeat：`Option<OwnedItem>` 不是 `Copy`，字面量 `[None; N]` 不成立，
        // 而字面量逐个列举会随 `MAX_OWNED` 反复失同步（8→16 那次就编译失败了）。
        const EMPTY: Option<OwnedItem> = None;
        Self {
            items: [EMPTY; MAX_OWNED],
            n: AtomicUsize::new(0),
        }
    }

    pub fn push(&mut self, m: mm::Mapping) -> Result<(), mm::MmError> {
        self.push_item(OwnedItem::Map(m))
    }

    /// 惰性区间柄入列（ADR-067）：`LazyHandle::drop` 解映射已填充页、归还帧并放手 VA 保留，
    /// 所以"任务结束账回基线"对这一臂同样由 `release_owned` 兑现，不加新路径。
    pub fn push_lazy(&mut self, h: mm::LazyHandle) -> Result<(), mm::MmError> {
        self.push_item(OwnedItem::Lazy(h))
    }

    /// 共享映射入列（ADR-074）：退出时由 `release_owned` 在**锁外** drop，
    /// 所以它的 shootdown 等待不会发生在持 RUNQ 的时候。
    pub fn push_asmap(&mut self, m: mm::AspaceMapping) -> Result<(), mm::MmError> {
        self.push_item(OwnedItem::AsMap(m))
    }

    /// 必须在同一次独占访问中检查并写入。count() 会隐藏回收标志，不能用于准入。
    fn append_start(&self, len: usize) -> Option<usize> {
        let n = self.n.load(Ordering::Relaxed);
        (n & OWNED_DRAIN_BIT == 0 && n.saturating_add(len) <= MAX_OWNED).then_some(n)
    }

    fn push_item(&mut self, it: OwnedItem) -> Result<(), mm::MmError> {
        let Some(n) = self.append_start(1) else {
            // 满了就把刚交来的项就地丢弃：`Map` 走 `Mapping::drop` 解映射并归还页框、
            // `Lazy` 走 `LazyHandle::drop` 归还整段区间、`AsMap` 走 `AspaceMapping::drop`
            // 清叶子并还帧参考——所以这里没有泄漏——调用方拿到 `Err` 会停下这条装载路径。
            // **注意**：这条就地丢弃只发生在装载路径（不持 RUNQ）；syscall 路径走
            // `own_current`，它满了会先放锁再丢，因为 AsMap 的 Drop 要等跨 CPU 回执。
            drop(it);
            return Err(mm::MmError::Unsupported);
        };
        self.items[n] = Some(it);
        self.n.store(n + 1, Ordering::Relaxed);
        Ok(())
    }

    pub fn count(&self) -> usize {
        self.n.load(Ordering::Relaxed) & !OWNED_DRAIN_BIT
    }

    /// 把整袋挂到**当前任务**名下，返回挂进去的条数。
    ///
    /// 产品启动路径用：`user::load_into` 在任务上下文里铺映射，但它把柄交回调用方而不是
    /// 直接入袋（用例要能自己丢弃并核账）。调用方若就这么让袋落地，子进程的代码/栈会在
    /// 函数返回时被解映射——所以先归创建者，再由 16 号的 `adopt_asmaps` 搬进子线程。
    /// 逐项走 `own_current`，"满了先放 RUNQ 再丢"那条纪律原样保留；中途失败时剩下的项
    /// 就地丢弃，这与 `push_item` 一样只发生在不持 RUNQ 的装载路径。
    pub fn into_current(self) -> Result<usize, mm::MmError> {
        let mut n = 0usize;
        for it in self.items {
            if let Some(it) = it {
                own_current(it)?;
                n += 1;
            }
        }
        Ok(n)
    }

    /// ADR-241（裁决 B）：按 VA 取出一条 `Map` 交给调用方持有，袋里不再有它。
    ///
    /// 用途：信箱（容器数据页）要**活过探针任务**——它在探针袋里的话，探针一退出就被
    /// `reap` 撤映射，内核窗口读不到 DONE（ADR-228~238 的竞态）。取出归测试持有、快照后
    /// 显式 drop，竞态按构造消失。**只搬出，不改其余项的释放语义**：swap-remove 把末项
    /// 补进空位，`release_owned` 逐项 drop、不依赖顺序。找不到回 `None`（调用方据此红）。
    pub fn take_map_at(&mut self, va: u64) -> Option<mm::Mapping> {
        let n = self.count();
        let idx = (0..n)
            .find(|&i| matches!(&self.items[i], Some(OwnedItem::Map(m)) if m.virt().0 == va))?;
        let it = self.items[idx].take()?;
        self.n.store(n - 1, Ordering::Relaxed);
        self.items[idx] = self.items[n - 1].take();
        match it {
            OwnedItem::Map(m) => Some(m),
            _ => None,
        }
    }
}

/// **`spawn` 因为「槽是 Free 但袋还满着」而跳过的次数**（ADR-244 观测）。
///
/// 非零就说明这条路径真的发生过：那个槽还没被 `reap` 收，它的映射（内核栈 4 页 +
/// 1 条 VA 保留）还挂在袋里。**跳过是对的**——`reap` 会在下一次抢占点收它；
/// 覆盖才是错的（见 `spawn_inner` 的选槽注释）。纯原子自增，不写串口（ADR-227）。
static SPAWN_SKIPPED_STALE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn spawn_skipped_stale() -> u64 {
    SPAWN_SKIPPED_STALE.load(Ordering::Relaxed)
}

/// 扫描前领取脏位，扫描期间的新登记留给下一次；收尾清位会吞掉迟到任务。
pub(crate) struct ReapSignal {
    dirty: core::sync::atomic::AtomicBool,
}

impl ReapSignal {
    pub(crate) const fn new() -> Self {
        Self { dirty: core::sync::atomic::AtomicBool::new(false) }
    }

    pub(crate) fn mark(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
    }

    pub(crate) fn scan<T>(&self, scan: impl FnOnce() -> T) -> Option<T> {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return None;
        }
        Some(scan())
    }
}

static REAP_SIGNAL: [ReapSignal; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { ReapSignal::new() }; crate::arch::x86_64::cpu::MAX_CPUS];

/// 本次运行里"任务结束后释放掉的映射数"（判据要看见回收真的发生过，而不是只看见状态变 Free）。
static REAP_RELEASED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn reap_released() -> u64 {
    REAP_RELEASED.load(Ordering::Relaxed)
}

/// `SYS_EXIT` 的内核侧：任务自己要求结束。
///
/// 只做三件事，顺序有意义：① 标 Free（不再被 `pick_next` 选中，也不会再被换进来）；
/// ② 资源**留在槽里**；③ 立重调度牌，让同一次中断出口就把 CPU 换给别人。
/// 释放由下一个不是它的上下文在抢占点做（见 `reap`）。
///
/// 为什么这里不直接 unmap：此刻 rsp 就在这个任务的内核栈里。当场解映射等于
/// 让下一次访存踩到一条已经不存在映射的地址 —— 那是 ring0 的 #PF，按 §9.2 直接 L4，
/// 而现场看起来会像"退出路径自己写坏了"。**这个错误我确实撞到过一次**（见 BACKLOG）。
pub fn exit_current(cpu: usize) {
    let me = current_of(cpu);
    terminate_task(me);
    mark_need(cpu);
}

/// 结束一个任务：标 Free，**但不动它的映射**。
///
/// 为什么不在这里直接释放：调用发生在任务自己的上下文里（`SYS_EXIT` 的处理路径就是它），
/// 它正站在要交出去的那条内核栈上。当场 unmap 就是下一次访存/取指故障，
/// 而且那是 ring0 的故障 ⇒ 按 §9.2 直接 L4。所以释放必须推迟到
/// "本 CPU 上跑的已经不是它"的那一刻，也就是 `reap`。
///
/// `terminate_task` 是同一个内部动作的旁观者版本（用例结束一个仍在跑的任务时用），
/// **不是**给用户态的接口：用户态只有一条 `SYS_EXIT`。
/// ADR-098：读一个任务名下的进程号。**必须在 `terminate_task` 之前读**——
/// 它把 `proc_id` 清成 `NO_PROC`（那是"进程归属跟着槽位走"的契约）。
/// 关会话时要靠这个号把僵尸进程收掉（`proc_reap`），否则子 AS 与页额度永远不回来。
pub fn task_proc_id(task: usize) -> Option<u16> {
    if task >= MAX_TASKS_TOTAL {
        return None;
    }
    let cpu = cpu_of(task);
    let s = rq(cpu);
    let p = s.tasks[slot_of(task)].proc_id;
    if p == crate::proc::NO_PROC {
        None
    } else {
        Some(p)
    }
}

// ---------------------------------------------------------------------------
// ADR-130（A2 切片）：**退出码寄存器**。3 号 SYS_EXIT 的 `rdi` 在分派器里被记进这里
// （`record_exit_code`），任务被终止时收尸点按这里的值写进进程结局——此前 3 号的
// `rdi` 无语义，`proc_thread_exited` 的退出码是收尸路径写死的常量（自然收工 0、
// 被杀/终止 1），17/19 号的等待者拿不到进程真正的退出码（execprobe 实测 Some(1)）。
// 高位 0x8000_0000 是"已记"标记：终止一个没自记过退出码的任务（被杀）仍按口径 1，
// 自记过（含 0）就按自记值——两类路径不互相污染。
static EXIT_CODES: [core::sync::atomic::AtomicU32; MAX_TASKS_TOTAL] = {
    const Z: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    [Z; MAX_TASKS_TOTAL]
};
/// 3 号分派器调用：记下本任务的退出码（`rdi`）。每个任务只记最后一次。
pub fn record_exit_code(task: usize, code: u32) {
    if task >= MAX_TASKS_TOTAL {
        return;
    }
    EXIT_CODES[task].store(code | 0x8000_0000, core::sync::atomic::Ordering::Release);
}
fn exit_code_recorded(task: usize) -> Option<u32> {
    let v = EXIT_CODES[task].load(core::sync::atomic::Ordering::Acquire);
    (v & 0x8000_0000 != 0).then(|| v & !0x8000_0000)
}

/// 内核侧握手：**保持**这一格不被 `reap` 收（ADR-754）。
///
/// 语义只有一句：置位期间，`reap` 即使看到 `Done`/`Free` **且袋里有映射**也不收它。
/// 它不改变可调度性（`Done` 仍然不可调度），不改变 `terminate_task` 的语义，
/// 也不改变谁拥有那些页——页的主人还是这个任务，只是"什么时候还"被推到了放行之后。
///
/// 为什么这是一个内核侧动作而不是用户侧：用户程序没有任何办法证明"我已经写完了、
/// 但请你先别收我"；它能做的只有自旋（ADR-751，fault 档撞 120s 超时）或睡眠
/// （本仓没有 sleep 号，且新号要裁决）。而用例本来就在内核里，知道什么时候读完了。
pub fn hold_task(task: usize) -> bool {
    if task >= MAX_TASKS_TOTAL {
        return false;
    }
    let cpu = cpu_of(task);
    let mut s = rq(cpu);
    let slot = slot_of(task);
    if s.tasks[slot].state == TaskState::Free {
        return false;
    }
    s.tasks[slot].held = true;
    true
}

/// 放掉保持位（ADR-754）。返回它之前是否真的保持着。
///
/// **放行不等于立刻收**：这里只清位 + 立回收牌，真正的解映射仍发生在下一个
/// 抢占点的 `reap` 里（ADR-027 的既有契约：释放必须发生在"本 CPU 上跑的不是它"之后）。
pub fn release_task(task: usize) -> bool {
    if task >= MAX_TASKS_TOTAL {
        return false;
    }
    let cpu = cpu_of(task);
    let was = {
        let mut s = rq(cpu);
        let slot = slot_of(task);
        let was = s.tasks[slot].held;
        s.tasks[slot].held = false;
        // 状态（held=false）与本 CPU 的回收牌必须在同一把 RUNQ 里发布：
        // 先解锁再 mark 的话，timer tick 可能恰好在中间抢占并把当前任务换走，
        // 它再也不会回来补这一句；本 CPU 就看不到这格已经可收（BACKLOG 144 同形）。
        if was {
            REAP_SIGNAL[cpu].mark();
        }
        was
    };
    if was {
        mark_need(cpu);
    }
    was
}

/// 这个任务当前是否被保持（ADR-754）。给用例与日志用的只读查询。
pub fn held_of(task: usize) -> bool {
    if task >= MAX_TASKS_TOTAL {
        return false;
    }
    let cpu = cpu_of(task);
    let s = rq(cpu);
    s.tasks[slot_of(task)].held
}

pub fn terminate_task(task: usize) -> bool {
    terminate_task_checked(task, None)
}

/// ADR-870：按 `(槽号, 任务 id)` 收槽，槽已复用给新住户则拒绝。
/// 信号化 kill 需要跨 `yield_now` 等待目标收尾，期间槽可能被回收复用；
/// 直接按槽号 terminate 会误杀新住户，因此 kill/fallback 路径都带 id 校验。
pub(crate) fn terminate_task_if(task: usize, expect_id: u32) -> bool {
    terminate_task_checked(task, Some(expect_id))
}

fn terminate_task_checked(task: usize, expect_id: Option<u32>) -> bool {
    if task >= MAX_TASKS_TOTAL {
        return false;
    }
    let cpu = cpu_of(task);
    let (slot, on_cpu_now, has_bag, was_blocked, dead_id, child_parent) = {
    let mut s = rq(cpu);
        let slot = slot_of(task);
        if s.tasks[slot].state == TaskState::Free {
            return false;
        }
        if let Some(want) = expect_id {
            if s.tasks[slot].id != want {
                return false;
            }
        }
        if s.tasks[slot].release_depth() != 0 {
            s.tasks[slot].request_termination();
            return false;
        }
        #[cfg(not(feature = "fault-xfer-term-no-defer"))]
        if s.current == task && crate::sync::open_lock_depth(cpu) != 0
            && crate::sync::request_open_lock_termination(cpu)
        {
            s.tasks[slot].request_termination();
            drop(s);
            mark_need(cpu);
            return false;
        }
        #[cfg(not(feature = "fault-xfer-term-no-defer"))]
        if s.current == task {
            crate::sync::cancel_open_lock_termination(cpu);
        }
        let was_blocked = match s.tasks[slot].state {
            TaskState::Blocked(tok) => Some(tok),
            _ => None,
        };
        // **2026-12-12**：记下「被标 Free 的这一刻它还没跑过吗」。
        //
        // `reap` 只是第二半；这里是第一半。两个数同时成立才能回答「谁先标的」。
        if s.tasks[slot].runs == 0 {
            TERM_NEVER_RAN.fetch_add(1, Ordering::Relaxed);
            TERM_NEVER_RAN_LAST_ID.store(s.tasks[slot].id, Ordering::Relaxed);
        }
        // ADR-869：在槽对外可见 Free **之前**清信号状态。清在锁外会留下 ABA 窗口：
        // 另一 CPU 可能已把槽复用给新任务并 raise 了信号，这里再清就会抹掉新住客的状态。
        signal::clear_task(task);
        s.tasks[slot].state = TaskState::Free;
        FS_BASE[slot].store(0, Ordering::Relaxed);
        s.tasks[slot].frame = 0;
        wake_clear(&mut s, slot);
        // 常驻身份跟着槽位走，所以释放时必须清掉：否则下一个复用这条槽的任务
        // 会白白拿到豁免（ADR-061 未决 1 那条 ABA 的同一家族）。
        s.tasks[slot].resident = false;
        // 保持位的放行点（ADR-754）：**从外面收槽**（用例读完槽之后的 `terminate_task`）。
        // **自退出不算**——`exit_current`（`SYS_EXIT` 的内核侧）也走这条函数：它只标
        // `Free`、把释放推迟到 `reap`。若在这里无条件清保持位，保持位会被探针自己的
        // `exit` 当场废掉（实测：`A spawned held=true` → 退出后 `held=false` → `reap` 收走）。
        // 所以只在"它不是本 CPU 的当前任务"时清；自退出时留着，`reap` 会跳过，
        // 直到用例收场或显式 `release_task`。
        if s.current != task {
            s.tasks[slot].held = false;
        }
        // 进程归属同理（W3 P3，ADR-073）：留着的话，复用这条槽的任务收工时会把
        // **别人的**进程线程计数减一次——那个进程就永远等不到结局。
        let dead_proc = s.tasks[slot].proc_id;
        s.tasks[slot].proc_id = crate::proc::NO_PROC;
        // AS 归属同样跟着槽位走（W3 P5b）：留着的话复用这条槽的任务会被换进一个
        // 已经销毁的表。契约是"任务先死、AS 后销毁"，这里把槽位那一侧清干净。
        s.tasks[slot].as_slot = NO_ASPACE;
        s.tasks[slot].as_pml4 = 0;
        s.entries[slot] = None;
        // **收工发布必须与 state=Free 同处一个临界区**（grind #6：s13 run-118 / s17 run-123
        // `t_reap_premise` 偶发 `状态=Free 名下=1 released 不变`）。
        // state=Free 一解锁就对外可见；若此后才置 REAP 牌/发等待信号，timer tick 可以
        // 在两句之间抢占一个“自己 terminate 自己”的任务：它已不可调度，再也不会回来
        // 补 mark/信号。REAP 牌进锁；两个 task_wait_signal 与 proc_thread_exited 只做
        // 原子读写、不取锁（PROC_STATE 是原子表），也必须在同一段里完成，否则等待者
        // 会看到任务已结束却收不到信号。
        let child_parent = if dead_proc != crate::proc::NO_PROC {
            let code = match exit_code_recorded(task) {
                Some(c) => c,
                None => 1,
            };
            crate::proc::proc_thread_exited(dead_proc, code)
        } else {
            None
        };
        REAP_SIGNAL[cpu].mark();
        task_wait_signal(TW_TASK, task as u32, 1);
        if dead_proc != crate::proc::NO_PROC {
            task_wait_signal(TW_PROC, u32::from(dead_proc), 1);
        }
        (slot, s.current == task, s.tasks[slot].owned.count() > 0, was_blocked, s.tasks[slot].id, child_parent)
    };
    // P6a：旁观者终止也算收工（这条路径把槽直接标 Free），等待者同样要收到发布
    // （已连同 state=Free 在锁内发布，见上面的临界区说明）。
    // P7b（欠账⑥）：阻塞着的任务还占着**两份注册**——等待链上的 waiter 与定时器轮里的项。
    // 只改任务槽的话这两份永久留着：槽会被 spawn 复用，而注册认的是槽下标，
    // 于是等待队列 16 格 / 轮 64 格杀够次数就再也等不了（实测 6 次杀 ⇒ 各漏 6 格）。
    // **必须在放掉 RUNQ 之后做**：WAITQ(5)/TIMER(6) 都在 RUNQ(8) 之内，持着 RUNQ 去取是反向嵌套。
    // 摘链与取消都用 token 里带的队列号；`timer_del_for_wait` 自己按 (task, token) 匹配，
    // 所以陈旧调用是无效操作，不会误删别人那一格。
    if let Some(tok) = was_blocked {
        if let Some(q) = crate::sync::wait_queue(tok.queue) {
            let _ = q.remove_task(task);
        }
        let _ = timer_del_for_wait(task, tok);
    }
    // 放掉队列锁之后再回收：`release_owned` 自己分段取锁，而它中间要 drop `Mapping`
    // （拿 VMM 锁、可能等 shootdown 回执）。拿着队列锁去等一把跨 CPU 的锁，等于把两条
    // 不变量绑成一条——这正是 ADR-047 决策 2 禁止的形状。
    if on_cpu_now {
        // 正在 CPU 上：等下一次抢占点换下去（`mark_need` 由调用方负责，
        // SYS_EXIT 的路径会立刻立牌；旁观者路径靠本 CPU 的下一次 tick）。
        // 句柄撤销留给 `reap`：它此刻还在跑，撤销会让它手上的句柄当场失效。
        REAP_SIGNAL[cpu].mark();
    } else {
        // 已经不在 CPU 上了，就地回收安全。**句柄也要在这里撤销**（W3 P5a 实测撞出来的漏洞）：
        // 撤销原来只在 `reap` 里做，而这条路径就地 release_owned 之后袋子空了 ⇒
        // `reap` 的 `has_bag` 闸把这一格跳过 ⇒ 句柄与它背后的 VMO/帧永远回不来。
        // 现场：probe 用例收场格 `live0->1 vmo0->1 free 少 2 帧`。
        // 放在放掉 RUNQ 之后：revoke_task 取 HANDLE(35)、其 VMO 归还在锁外取 VMM(20)。
        #[cfg(feature = "handles")]
        crate::handle::revoke_task(task, dead_id);
        // ADR-730: same for exit/kill path.
        let _ = mm::lazy_release_task(task as u32);
        // **ADR-346 WP-1a 的另一半**：XSAVE 区也在这里归还。
        //
        // 这条路径把槽直接标 `Free` 并就地 `release_owned`，袋子当场清空 ⇒ 之后的 `reap`
        // 会因 `!has_bag` 永远跳过这一格 ⇒ 区再也回不来。实测：init 每次被监督者重启漏
        // 1 页、帧号逐次连续（`build/run-27000.log`，`xsave+`/`xsave-` 账 60/32）。
        release_xsave(cpu, slot);
        // ADR-362 §6 未决 2：**任务退出时清显示所有权**。
        // 不接这一步的话，一次客户端崩溃就把屏幕永久锁死 —— 后续谁 ACQUIRE 都回 Busy，
        // 表现是"起不来像卡住"。放在 revoke_task 旁边：同一个"任务确实没了"的时刻。
        #[cfg(feature = "framebuffer")]
        crate::display::submit::force_release_for(task, dead_id);
        // ADR-244：带 `dead_id` 进去。这个槽在我们放锁之后可能已被 `reap`
        // 收掉并**复用**给新任务；那时收它就是把新住户的袋子抢走。
        // 校验放在 `release_owned` 取 RUNQ 的那个临界区里，与取袋同一个原子步骤。
        if has_bag {
            release_owned_checked(cpu, slot, Some(dead_id));
        }
    }
    notify_child_exit(child_parent);
    true
}

/// 释放某个槽位名下的映射。**调用前必须确认这个槽位不在本 CPU 上运行**。
/// 退一份共享映射的页额度账（P6b 余下）。**只在放锁之后调**：它要取 VMM（proc 表在那里），
/// `release_owned`、`discard_asmaps` 和 `own_current` 满而丢弃时都已放 RUNQ。
/// 退账故意放在 sched 而不是 mm：`AspaceMapping::drop` 在 memory 模块里，让它调 proc
/// 就是 `memory → sched` 的新边，会把 sched 拖进冻结的核心环（P5c-1 实测过同形状）。
fn refund_asmap(it: &OwnedItem) {
    if let OwnedItem::AsMap(m) = it {
        if let Some(slot) = m.as_slot() {
            if let Some(job) = crate::proc::job_of_aspace(slot) {
                crate::proc::job_refund_pages(job, m.pages() as u64);
            }
        }
    }
}


/// **「某个被回收任务的 owned 里含容器段」的次数**（ADR-229）。
static CONTAINER_OWNED_SLOTS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// 最近一次命中时的 slot 号。
static CONTAINER_OWNED_LAST: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);

/// 读「被回收任务里含容器段的次数」与「最近命中的 slot」（ADR-229）。
pub fn container_owned_stats() -> (u32, u32) {
    (
        CONTAINER_OWNED_SLOTS.load(Ordering::Relaxed),
        CONTAINER_OWNED_LAST.load(Ordering::Relaxed),
    )
}
/// `release_owned` 被调了几次、一共放出几条项（ADR-244 观测）。纯原子，不写串口。
/// 「因为槽已被复用而拒绝回收」的次数（ADR-244）。
static RELEASE_STALE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn release_stale() -> u64 {
    RELEASE_STALE.load(Ordering::Relaxed)
}

static RELEASE_OWNED_CALLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static RELEASE_OWNED_ITEMS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
// 只由 ktest 置位：在袋子搬出槽位后主动换人，确定性检查宿主栈生命周期。
// 存的是目标任务的全局下标 + 1（0 = 关闭）。只认这个任务自己的回收：全局 bool
// 会被同一窗口里别的任务（如宿主杀 victim 时就地回收）消费掉，HIT 提前置位。
pub(crate) static REAP_YIELD_PROBE: AtomicUsize = AtomicUsize::new(0);
// 只由 ktest 使用：同一次探针已经走到换人点（release_depth 已加、袋已搬出）。
// 主线程必须等这个信号再 terminate_task(host)，否则会抢在宿主进 release_owned
// 之前把宿主标 Free（KVM/多核下实测偶发 host-race: resumed=false）。
pub(crate) static REAP_YIELD_HIT: AtomicBool = AtomicBool::new(false);
// 只由 ktest 置位：探针换人后若为 true 就继续让出，直到测试把「槽复用已完成」的门打开。
// 默认 false（host-race 用例行为不变）；reuse-slot 用例用它避免 BSP 看到 HIT 后还没
// 来得及 spawn，宿主就被调度回去先清了旧字段。
pub(crate) static REAP_YIELD_HOLD: AtomicBool = AtomicBool::new(false);
// 探针命中的宿主下标（只由 ktest 驱动的探针写；`release_host_exit` 用它认出"是哪个宿主"）。
pub(crate) static REAP_PROBE_HOST: AtomicUsize = AtomicUsize::new(usize::MAX);
// 探针宿主已经走完 `release_host_exit`（release_depth 归零）的见证。
// 为什么不能拿用例里的 `HOST_RACE_RESUMED` 当判据：宿主在 `release_host_exit` 把 depth
// 降到 0 之后、返回到用例代码存 RESUMED 之前，可能被 tick 在抢占点上合法换下
// （此时 depth 已是 0、pending 未置位），随后 BSP 的 `terminate_task(host)` 会直接
// 成功把它标成 Free（frame=0，不再被调度）——KVM 四核确定性复现（run 50608482417）。
// 判据要证的是"持袋期没被杀、清理出口走完"：depth 归零这一刻本身就是见证。
pub(crate) static REAP_HOST_EXIT_DONE: AtomicBool = AtomicBool::new(false);

pub fn release_owned_stats() -> (u64, u64) {
    (
        RELEASE_OWNED_CALLS.load(Ordering::Relaxed),
        RELEASE_OWNED_ITEMS.load(Ordering::Relaxed),
    )
}

fn release_owned(cpu: usize, slot: usize) {
    release_owned_checked(cpu, slot, None);
}

fn release_host_enter() -> usize {
    let host = current_of(crate::arch::x86_64::cpu::self_slot());
    let cpu = cpu_of(host);
    let mut s = rq(cpu);
    s.tasks[slot_of(host)].add_release_depth();
    host
}

fn release_host_exit(host: usize) {
    let cpu = cpu_of(host);
    let (pending, zero) = {
        let mut s = rq(cpu);
        let task = &mut s.tasks[slot_of(host)];
        task.sub_release_depth();
        let zero = task.release_depth() == 0;
        (zero && task.take_termination_pending(), zero)
    };
    // 持袋期到此结束：先记见证，再兑现待办（兑现里可能把自己标 Free / 置抢占牌）。
    if zero && host == REAP_PROBE_HOST.load(Ordering::Acquire) {
        REAP_HOST_EXIT_DONE.store(true, Ordering::Release);
    }
    if pending {
        let _ = terminate_task(host);
        mark_need(cpu);
    }
}

/// 同上，但**带一个 id 校验**（ADR-244）：只有槽的当前住户仍是 `want_id` 才收。
///
/// ## 为什么需要它（这是本轮定位到的真根因）
///
/// `terminate_task` 在持 RUNQ 时读一次 `has_bag`（= `owned.n > 0`），放锁之后才调
/// `release_owned`。这个窗口里**同一个槽可以被别的路径收掉**（`reap` 的抢占点扫的是
/// 「Free 且 has_bag」的格，两条路径都能命中同一格）。于是第二次进来时袋已经空了。
///
/// 实测（`t_q2_workload_slots`，加了按 slot 的调用序日志）：
///   #36 slot=6 放出=1
///   #37 slot=7 放出=0    ← 这一格：`has_bag` 为真，进来时袋已空
///   #38 slot=8 放出=1
/// 那一跑正是红的：`回滚不成立 f97419->97415(差 -4) va21->22(差 1)`。
/// **袋子没人搬走过**（同一跑 `va: 拒绝放手的保留 12→12`，零拒绝），
/// 所以漏的不是「放手被拒」，而是「**根本没人放手**」——那条内核对映射在
/// 第一次 `release_owned` 之外的地方消失了。
///
/// 带 id 校验之后：槽被复用时旧调用**直接拒绝**，不会去动新住户的袋子，
/// 而且多一条可数的证据（`RELEASE_STALE`）告诉下一个人这件事真的发生过。
fn release_owned_checked(cpu: usize, slot: usize, want_id: Option<u32>) {
    // **ADR-229：按 slot 分桶记录「哪个任务释放了容器段映射」**。
    //
    // ADR-228 已证明「窗口内某被 reap 任务的 owned 含容器段」，但不知道是哪个。
    // 这里在**搬出映射之前**读一遍 VA，把 slot 记进位图 —— 纯原子操作，
    // 不写串口（ADR-227 的教训：写串口会改变时序让偶发消失）。
    #[cfg(feature = "unmap-trace")]
    {
        let s0 = rq(cpu);
        let n0 = s0.tasks[slot].owned.count();
        let mut hit = false;
        for i in 0..n0.min(MAX_OWNED) {
            if let Some(OwnedItem::Map(m)) = s0.tasks[slot].owned.items[i].as_ref() {
                let v = m.virt();
                if v.0 >= 0x1000_c0000 && v.0 < 0x1000_d0000 {
                    hit = true;
                }
            }
        }
        drop(s0);
        if hit {
            CONTAINER_OWNED_SLOTS.fetch_add(1, Ordering::Relaxed);
            CONTAINER_OWNED_LAST.store(slot as u32, Ordering::Relaxed);
        }
    }
    let host = release_host_enter();
    // 栈水位的 (lo, hi, tid) 必须与"取袋"在同一个临界区里捕获，而且只有本调用
    // 真的拿到了袋（released > 0）才有资格扫。
    let mut stack_sample: Option<(u64, u64, u32)> = None;
    let taken_id: u32;
    let pending: usize;
    {
        let s = rq(cpu);
        // ADR-244：槽被复用了就什么都不做 —— 这个槽现在住的是别人。
        if let Some(want) = want_id {
            if s.tasks[slot].id != want {
                RELEASE_STALE.fetch_add(1, Ordering::Relaxed);
                drop(s);
                release_host_exit(host);
                return;
            }
        }
        taken_id = s.tasks[slot].id;
        let raw = s.tasks[slot].owned.n.load(Ordering::Relaxed);
        if raw & OWNED_DRAIN_BIT != 0 {
            // 已有另一个 release 路径认领了这袋（跨核 terminate 与本核 reap 相撞）：
            // 它负责 drop 与清栈界；这里不能重复扫栈或取项，否则会读到已撤映射的栈。
            drop(s);
            release_host_exit(host);
            return;
        }
        pending = raw;
        if pending > 0 {
            // ADR-899：整袋留在槽位数组里，仅置"DRAIN"位锁住槽复用；不复制到栈上。
            // `count()` 掩掉该位但返回剩余条数，槽分配判据仍会跳过本槽。
            s.tasks[slot].owned.n.store(raw | OWNED_DRAIN_BIT, Ordering::Relaxed);
            let t = &s.tasks[slot];
            if t.kstack_lo != 0 && t.kstack_hi > t.kstack_lo {
                stack_sample = Some((t.kstack_lo, t.kstack_hi, t.id));
            }
        }
    }
    // 栈还在（映射句柄仍在槽位数组里，还没 drop），先读一次水位。
    if let Some((lo, hi, tid)) = stack_sample {
        // SAFETY: lo..hi 是这段由槽位数组独占持有、尚未 drop 的旧栈映射。
        let used = stack_used(lo, hi);
        let cap = (hi - lo) as usize;
        fold_watermark(tid, used, cap);
        if used * 4 >= cap * 3 {
            crate::log_info!(
                "stack: task={} used={}/{} ({}%)",
                tid,
                used,
                cap,
                used * 100 / cap
            );
        }
    }
    let mut released = 0usize;
    let mut left_total = pending;
    while left_total > 0 {
        let item = {
            let mut s = rq(cpu);
            if s.tasks[slot].id != taken_id {
                // 理论上 DRAIN 位阻止复用；真撞上就停手，绝不碰新住户。
                break;
            }
            let mut got = None;
            let mut i = 0usize;
            while i < MAX_OWNED {
                if let Some(it) = s.tasks[slot].owned.items[i].take() {
                    got = Some(it);
                    break;
                }
                i += 1;
            }
            let left = left_total.saturating_sub(1);
            s.tasks[slot].owned.n.store(
                if left > 0 { left | OWNED_DRAIN_BIT } else { 0 },
                Ordering::Relaxed,
            );
            got
        };
        if let Some(it) = item {
            refund_asmap(&it);
            drop(it);
            released += 1;
        }
        left_total = left_total.saturating_sub(1);
    }
    if released > 0 {
        REAP_RELEASED.fetch_add(released as u64, Ordering::Relaxed);
    }
    RELEASE_OWNED_CALLS.fetch_add(1, Ordering::Relaxed);
    RELEASE_OWNED_ITEMS.fetch_add(released as u64, Ordering::Relaxed);

    // 只认**当前正在执行回收的宿主任务**：槽位参数是"被收的那个任务的槽"，
    // 不是宿主自己。看谁在执行，才能保证探针命中的是宿主栈上的这笔释放。
    //
    // 整袋已逐项 drop、槽位在逻辑上已空，此处与旧实现一样允许同槽复用；
    // 探针回来后仍按 taken_id 守卫清旧任务的栈界字段。
    let probe_target = current_of(cpu) + 1;
    if REAP_YIELD_PROBE.compare_exchange(probe_target, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        REAP_PROBE_HOST.store(current_of(cpu), Ordering::Release);
        REAP_YIELD_HIT.store(true, Ordering::Release);
        yield_now();
        while REAP_YIELD_HOLD.load(Ordering::Acquire) {
            yield_now();
        }
    }

    let mut s = rq(cpu);
    // 清字段也必须按取袋时的旧 id 守卫：取袋后槽已满足 spawn 的「Free 且袋空」，
    // 本调用在 drop(bag) 期间被抢占、别的任务把槽复用掉时，无条件清会把新住户的
    // 栈界抹掉（连带 preempt_point 的帧在栈上检查与栈水位量具一起坏）。
    if s.tasks[slot].id == taken_id {
        s.tasks[slot].kstack_lo = 0;
        s.tasks[slot].kstack_hi = 0;
        s.tasks[slot].kstack_top = 0;
        s.tasks[slot].stack_lo = 0;
        s.tasks[slot].stack_hi = 0;
        s.tasks[slot].guarded = false;
    }
    drop(s);
    release_host_exit(host);
}

/// 抢占点上的回收：把本 CPU 队列里"已 Free、还牵着映射、且不是当前任务"的槽位放手。
///
/// `skip = current` 这一条是全部的要点：当前任务正站在自己的内核栈上，
/// 它的映射（如果有）在这一刻**不能**解映射。所以退出时先标 Free、把资源留在槽里，
/// 等这个 CPU 换别人上来之后再收。

/// **`reap` 被 `gi == cur` 挡住的次数**（ADR-232 观测）。
static REAP_BLOCKED_BY_CUR: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// **`reap` 真的回收了一个槽的次数**。
static REAP_RETIRED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// 其中「回收时状态是 `Done`」的次数（= 可能是还没跑完的）。
static REAP_RETIRED_DONE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// **2026-12-12**：`reap` 撤掉的槽里，有多少是**一次都没被调度过**的（`runs == 0`）。
///
/// 为什么要有这个数：`mlprobe` 与 `heapprobe` 两族的失败读数都是
/// 「任务被 spawn 了、`runs=0`、槽已 `Free`」—— 而 `reap` 只回收 `st ∈ {Free, Done}` 的槽，
/// 所以顺序必然是「先有人把它标 Free/Done，`reap` 才撤页」。
///
/// **这个计数器不回答「谁标的」**，只回答「被撤掉的里面有多少是没跑过的」。
/// 前者要在热路径打日志（ADR-749 的教训：热路径串口会把 shootdown 超时放大），
/// 后者只是一个 `fetch_add`，不动时序。
static REAP_RETIRED_NEVER_RAN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 读「`reap` 撤掉的槽里 `runs == 0` 的条数」。
pub fn reap_retired_never_ran() -> u32 {
    REAP_RETIRED_NEVER_RAN.load(Ordering::Relaxed)
}

/// **2026-12-12**：`reap` 因为「袋是空的」而跳过的次数。
///
/// 这条与 `REAP_RETIRED_NEVER_RAN` 是一对：若前者恒 0 而后者也恒 0，
/// 说明 `reap` **既没收过没跑过的槽、也没因为没袋而跳过** —— 那么「页是谁撤的」就另有其人。
static REAP_SKIPPED_NO_BAG: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 读「`reap` 因袋空而跳过的次数」。
pub fn reap_skipped_no_bag() -> u32 {
    REAP_SKIPPED_NO_BAG.load(Ordering::Relaxed)
}

/// **2026-12-13（ADR-754）**：`reap` 因为保持位（`held`）而跳过一格 `Done`/`Free` 的次数。
///
/// 这个数存在的理由与 `reap_skipped_no_bag` 一样：**让"闸真的咬住了"可查**。
/// 只跑绿不够——保持位若从头到尾没被 `reap` 看见过，那它可能只是"没人来收"，
/// 而不是"被挡住了"。负样本档里它必然大于 0，正向档里也应该大于 0。
static REAP_HELD_SKIPPED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 读「`reap` 因保持位跳过的次数」。
pub fn reap_held_skipped() -> u32 {
    REAP_HELD_SKIPPED.load(Ordering::Relaxed)
}

/// **2026-12-12**：`terminate_task` 把 `runs == 0` 的任务标成 `Free` 的次数，以及最后一次的**任务 id**。
///
/// 为什么需要它：`reap` 只是「标 Free/Done ⇒ 撤页」的**第二半**（本轮已用 `reapNeverRan` 证明
/// 它确实在收 `runs==0` 的槽）。所以现在要问的是**第一半**：谁把它标成 `Free` 的。
///
/// 能标 `Free` 的只有 `terminate_task` 这一处（`kill_current` 标的是 `Done`）。
/// 所以这里记两个数就够：次数 + 最后一次的 `id`（`NEXT_ID` 单调，回绕前不会撞）。
///
/// **不是热路径**：`terminate_task` 只在收工/杀任务时调，不在 tick 上。
static TERM_NEVER_RAN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// 最后一次被 `terminate_task` 标 Free 的 `runs==0` 任务的 id（0 = 还没有过）。
static TERM_NEVER_RAN_LAST_ID: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 读 `(次数, 最后一次的任务 id)`。
pub fn term_never_ran() -> (u32, u32) {
    (
        TERM_NEVER_RAN.load(Ordering::Relaxed),
        TERM_NEVER_RAN_LAST_ID.load(Ordering::Relaxed),
    )
}

/// 读 `reap` 的三个观测计数（ADR-232）：(被 cur 挡住, 回收总数, 其中 Done)。
pub fn reap_observations() -> (u32, u32, u32) {
    (
        REAP_BLOCKED_BY_CUR.load(Ordering::Relaxed),
        REAP_RETIRED.load(Ordering::Relaxed),
        REAP_RETIRED_DONE.load(Ordering::Relaxed),
    )
}

/// **最近一次被回收槽的 gi**（ADR-233 观测）。
static REAP_LAST_GI: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);
/// **最近一次回收时，那个槽的 owned 里有没有容器段**（1 = 有）。
static REAP_LAST_HAD_CONTAINER: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 读「最近被回收的 gi」与「它是否含容器段」（ADR-233）。
pub fn reap_last() -> (u32, bool) {
    (
        REAP_LAST_GI.load(Ordering::Relaxed),
        REAP_LAST_HAD_CONTAINER.load(Ordering::Relaxed) != 0,
    )
}
pub(crate) fn reap_host_safe(state: TaskState) -> bool {
    matches!(state, TaskState::Runnable | TaskState::Running)
}

/// 锁外释放一个已经转走所有权的 XSAVE 区（**ADR-346 WP-1a**）。
///
/// 所有权在 `reap` 的临界区里转走（`xsave_pa` 清零），这里只做 `phys_free`：
/// PMM 的锁不能在 RUNQ 之内取（与 `revoke_task` 同一理由）。
fn free_xsave(pa: u64, pages: u16) {
    crate::arch::x86_64::fpu::free_area(crate::arch::x86_64::fpu::XsaveArea {
        pa,
        pages: pages as usize,
    });
}

/// 锁内转走某个槽的 XSAVE 区所有权，锁外释放（**ADR-346 WP-1a** 的旁观者终止那一半）。
///
/// `terminate_task` 会先把袋子就地清空并把槽标 `Free` ⇒ 之后的 `reap` 看不到袋子，
/// 不在这里还就再也还不掉（S5 每次 init 重启漏 1 页，`build/run-27000.log`）。
/// 取值与清零在同一段临界区：`xsave_pa != 0` 是「区还活着」的唯一凭据，
/// 它与 `reap` 那条路径互不双还。
fn release_xsave(cpu: usize, slot: usize) {
    let taken = {
        let mut s = rq(cpu);
        let pa = s.tasks[slot].xsave_pa;
        let pages = s.tasks[slot].xsave_pages;
        s.tasks[slot].xsave_pa = 0;
        s.tasks[slot].xsave_pages = 0;
        if pa != 0 { Some((pa, pages)) } else { None }
    };
    if let Some((pa, pages)) = taken {
        free_xsave(pa, pages);
    }
}

pub fn reap(cpu: usize) -> usize {
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS {
        return 0;
    }
    let Some(retired) = REAP_SIGNAL[cpu].scan(|| {
        let cur = current_of(cpu);
        // 局部 bag 挂在当前栈上；Done/Free 上下文随时可能被回收，不能在其中 drop 别人的栈。
        let host_state = rq(cpu).tasks[slot_of(cur)].state;
        if !reap_host_safe(host_state) {
            REAP_SIGNAL[cpu].mark();
            return 0;
        }
        let mut retired = 0usize;
        for slot in 0..MAX_TASKS {
            let gi = gidx(cpu, slot);
            // 一轮里这一格只取放一次队列锁（原来是 3~4 次：state、has_bag、id 各一次）。
            // 这不是微优化——A/B 之后必须把抢占点上的锁流量降下来（ADR-048 未决 1）。
            // `continue` 从这个块里离开时句柄先析构，不会带着锁跳出循环体。
            // **ADR-234：`has_c` 在同一个临界区里算**。
            //
            // ADR-233 为了读 `owned` 又取了一次 `rq(cpu)`，结果偶发消失（0/20）。
            // ADR-232 已证明「无锁 fetch_add 不干扰」—— 差别就在「有没有取锁」。
            // 所以这里把 `owned` 的遍历并进**本来就要取的那次锁**，不多取一次。
            let (st, has_bag, _id, has_c, release_depth, held, xsave) = {
                let mut s = rq(cpu);
                let st = s.tasks[slot].state;
                let n0 = s.tasks[slot].owned.count();
                let mut has_c = false;
                for k in 0..n0.min(MAX_OWNED) {
                    if let Some(OwnedItem::Map(m)) = s.tasks[slot].owned.items[k].as_ref() {
                        let v = m.virt();
                        if v.0 >= 0x1000_c0000 && v.0 < 0x1000_d0000 { has_c = true; }
                    }
                }
                // Done 的判定带 `|| st == Done` 是因为"被杀但映射为空"也要归化成 Free，
                // 否则槽位永远停在 Done —— 那正是 M4-1 撞过的"队列被占满"的形状。
                let has_bag = s.tasks[slot].owned.count() > 0 || st == TaskState::Done;
                let id = s.tasks[slot].id;
                let rd = s.tasks[slot].release_depth();
                let held = s.tasks[slot].held;
                // **ADR-346 WP-1a：XSAVE 区的所有权在这一段临界区里一次转走。**
                //
                // 只在「这一格确实要收」的三个闸都过了之后取（Done/Free、release_depth==0、
                // 不是当前栈上的任务、没被保持位挡住）——否则取了又 `continue` 就是漏。
                // 与槽状态同一把锁：`spawn_*` 要么先拿到锁（那这一格就不是 Free，下面看得到），
                // 要么后拿到锁（那时 `xsave_pa` 已是 0，它会重新分配）。
                let mut xsave = None;
                if (st == TaskState::Free || st == TaskState::Done) && rd == 0 && !held && gi != cur {
                    let pa = s.tasks[slot].xsave_pa;
                    if pa != 0 {
                        xsave = Some((pa, s.tasks[slot].xsave_pages));
                        s.tasks[slot].xsave_pa = 0;
                        s.tasks[slot].xsave_pages = 0;
                    }
                }
                (st, has_bag, id, has_c, rd, held, xsave)
            };
            if st != TaskState::Free && st != TaskState::Done {
                continue;
            }
            if release_depth != 0 {
                REAP_SIGNAL[cpu].mark();
                continue;
            }
            // **ADR-754**：内核侧握手的保持位。用例要在探针退出之后读 `.slots`，
            // 而页一旦被这一格收走就再也读不到。保持位是**唯一**挡这里的闸——
            // 它挡的只是"收"，不是"调度"；放行由 `release_task`/`terminate_task` 做。
            if held {
                REAP_HELD_SKIPPED.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            // **2026-12-12（修正一次自己的量具错）**：这一格必须在 `!has_bag` 之**前**。
            //
            // 第一版把它放在了 `!has_bag { continue }` **之后** ⇒ 「没跑过**且**袋空」的槽只进 `reapNoBag`，
            // 永远到不了这一格 ⇒ 读数恒为 0，而那个 0 被读成「`reap` 没收过没跑过的槽」。
            // 实测：`reapNoBag ≈ 2024`、`reapNeverRan = 0` —— 两个数同时成立，本身就是矛盾。
            // 这是本仓库那条「量具自己也会错」的又一次：计数器的**位置**改变了它的含义。
            if runs_of(gi) == 0 {
                REAP_RETIRED_NEVER_RAN.fetch_add(1, Ordering::Relaxed);
            }
            // **ADR-346 WP-1a：XSAVE 区的归还点，位置有两条硬约束。**
            //
            // ① 与袋子无关，必须在 `!has_bag` 闸**之前**：`terminate_task` 会先把袋子
            //    就地清空 ⇒ 落在闸之后就永远走不到，每杀一个任务漏一页
            //    （S5 每次 init 重启漏 1 页，`build/run-27000.log` 的 `xsave+`/`xsave-` 账 60/32）。
            // ② 值在上面那段临界区里已经转走（`gi == cur` 的不取），这里只做锁外释放。
            if let Some((pa, pages)) = xsave {
                free_xsave(pa, pages);
            }
            if !has_bag {
                REAP_SKIPPED_NO_BAG.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            if gi == cur {
                // 当前栈不能解映射；重新置脏，换人后的下一次抢占点必须再扫。
                REAP_BLOCKED_BY_CUR.fetch_add(1, Ordering::Relaxed);
                REAP_SIGNAL[cpu].mark();
                continue;
            }
            // **ADR-232 观测**：真的要收了。看「收的是不是还没跑完的任务」。
            REAP_RETIRED.fetch_add(1, Ordering::Relaxed);
            if st == TaskState::Done {
                REAP_RETIRED_DONE.fetch_add(1, Ordering::Relaxed);
            }
            // **ADR-234 观测**：只 store，不再取锁。
            REAP_LAST_GI.store(gi as u32, Ordering::Relaxed);
            if has_c { REAP_LAST_HAD_CONTAINER.store(1, Ordering::Relaxed); }
            // 任务退出撤销：句柄表里 owner 两格都对的表项在这里清掉。**这是唯一安全的时刻**——
            // 它的内核栈与用户页都已经不会再被踩（设计 §7）。只读文件对象不持有页框，账只记在手柄表里。
            #[cfg(feature = "handles")]
            crate::handle::revoke_task(gi, _id);
            // ADR-730: release lazy regions owned by this task (no munmap needed).
            let _ = mm::lazy_release_task(gi as u32);
            // ADR-362 §6 未决 2：清显示所有权（与上面 `revoke_task` 同一时刻、同一理由）。
            #[cfg(feature = "framebuffer")]
            crate::display::submit::force_release_for(gi, _id);
            release_owned(cpu, slot);
            let mut s = rq(cpu);
            // ADR-869：自退出/被杀（Done）经 reap 归化成 Free 时同样清信号状态；
            // 在锁内置 Free 之前清，避免槽被复用后再清到新住客（与 terminate_task 同一条 ABA 纪律）。
            signal::clear_task(gi);
            s.tasks[slot].state = TaskState::Free;
        FS_BASE[slot].store(0, Ordering::Relaxed);
            s.tasks[slot].frame = 0;
            s.tasks[slot].runs = 0;
            wake_clear(&mut s, slot);
            s.entries[slot] = None;
            retired += 1;
        }
        retired
    }) else {
        return 0;
    };
    retired
}

const EMPTY_TASK: Task = Task {
    id: 0,
    frame: 0,
    kstack_lo: 0,
    kstack_hi: 0,
    kstack_top: 0,
    stack_lo: 0,
    stack_hi: 0,
    guarded: false,
    filled: false,
    state: TaskState::Free,
    user: false,
    xsave_pa: 0,
    xsave_pages: 0,
    resident: false,
    never_ran: false,
    held: false,
    proc_id: crate::proc::NO_PROC,
    as_slot: NO_ASPACE,
    #[cfg(feature = "handles")]
    cred: None,
    as_pml4: 0,
    on_cpu: 0,
    runs: 0,
    left_tsc: 0,
    switch_tsc: 0,
    busy_tsc: 0,
    owned: OwnedSet::new(),
};

/// 一条 CPU 的运行队列。`current` 与 `tasks` 必须放在一起：
/// 把 `current` 做成全局的话，"谁在跑"这件事就又是两个核共用的一个格子。
struct RunQueue {
    tasks: [Task; MAX_TASKS],
    /// 本 CPU 正在跑的任务（全局下标）。每条队列只由自己的 CPU 读写，见模块头第 2 条。
    current: usize,
    entries: [Option<fn() -> !>; MAX_TASKS],
    /// 唤醒偏好位图（ADR-764）：`wake_task` 把 `Blocked -> Runnable` 的槽位置 1，
    /// `pick_next` 先在这一位图里按轮转序挑人，挑中即清。只在持有 RUNQ 锁时读写。
    wake_bits: [u64; WAKE_WORDS],
}

/// `MAX_TASKS` 必须能被 64 整除（当前 256）；不整除时下面的 const 断言会当场编译失败。
const WAKE_WORDS: usize = MAX_TASKS.div_ceil(64);
const _: () = assert!(MAX_TASKS <= WAKE_WORDS * 64);

const EMPTY_QUEUE: RunQueue = RunQueue {
    tasks: [EMPTY_TASK; MAX_TASKS],
    current: 0,
    entries: [None; MAX_TASKS],
    wake_bits: [0; WAKE_WORDS],
};

/// 在持 RUNQ 锁时给槽置唤醒位（ADR-764）。
#[inline]
fn wake_mark(s: &mut RunQueue, slot: usize) {
    if slot < MAX_TASKS {
        s.wake_bits[slot / 64] |= 1u64 << (slot % 64);
    }
}

/// 清除槽的唤醒位（任务终止、回收、复用与重新阻塞时调用，避免 ABA）。
#[inline]
fn wake_clear(s: &mut RunQueue, slot: usize) {
    if slot < MAX_TASKS {
        s.wake_bits[slot / 64] &= !(1u64 << (slot % 64));
    }
}

/// `spawn_inner` 的步骤追踪（BACKLOG §470）。
///
/// **为什么是函数不是宏**：`spawn_user` 在 `spawn_inner` 之前，而 `macro_rules!`
/// 的作用域是定义点之后。函数没有这个限制，而且内联后开销一样。
#[inline]
fn strace(step: &'static str) {
    if SPAWN_TRACE.load(core::sync::atomic::Ordering::Relaxed) {
        crate::log_info!("spawn: {}", step);
    }
}

#[repr(C, align(64))]
struct QueueCell {
    lock: crate::sync::IrqSpinLock<()>,
    data: core::cell::UnsafeCell<RunQueue>,
}
// SAFETY: 队列的**写**只发生在持有 `lock`（`RANK_RUNQ`，取锁即关 IF）的时候，
// 由 `RqLock` 这个句柄保证——拿不到句柄就改不了 `data`。
// 剩下的一类访问是**跨核只读快照**（`state_of`/`current_of`/`runs_of` 等），
// 它们刻意不取锁：那是观测用的弱读，判据只用它做"归属对不对"这类断言，
// 不参与任何调度决定（要按它决定就得先有迁移协议，ADR-047 的 P9）。
// ADR-047 之前这段论证是"每条队列只由它自己的 CPU 读写"，那是靠人守的事实；
// 现在写权归锁，所以这条 unsafe 的凭据换成了锁本身。
unsafe impl Sync for QueueCell {}
static RQ: [QueueCell; crate::arch::x86_64::cpu::MAX_CPUS] = [const {
    QueueCell { lock: crate::sync::IrqSpinLock::new_isr_taken(crate::sync::RANK_RUNQ, ()), data: core::cell::UnsafeCell::new(EMPTY_QUEUE) }
}; crate::arch::x86_64::cpu::MAX_CPUS];

/// 一条队列的所有权句柄：持有它 = 本 CPU 关着中断独占这条队列。
///
/// 两条规矩（ADR-047）：
/// * **不许跨过 `context_load`**——换栈时本句柄的 `Drop` 不会在预期位置执行，
///   per-CPU 的等级栈与 IF 归属会一起错位（`lock-order.md` 的 M3b-1 那一节）；
/// * **不许在句柄活着的时候 `drop Mapping` / 等 shootdown 回执**——那是拿队列锁去等一把
///   跨 CPU 的锁，两条不变量会绑成一条（`release_owned` 因此自己分段取锁）。
struct RqLock {
    cell: &'static QueueCell,
    _g: crate::sync::IrqGuard<'static, ()>,
}

impl core::ops::Deref for RqLock {
    type Target = RunQueue;
    fn deref(&self) -> &RunQueue {
        // SAFETY: 见 QueueCell——`_g` 证明本 CPU 持有这条队列的 RANK_RUNQ 锁。
        unsafe { &*self.cell.data.get() }
    }
}

impl core::ops::DerefMut for RqLock {
    fn deref_mut(&mut self) -> &mut RunQueue {
        // SAFETY: 同上；`&mut self` 保证同一时刻只有一个可变句柄。
        unsafe { &mut *self.cell.data.get() }
    }
}

/// 每条 CPU 的调度标志，**一行一条缓存行**：三个原子数组按 CPU 铺开时，
/// 八个原子量正好挤在同一条 64 字节行里，而它就在被测路径正中间（读 `NEED_RESCHED`、写 `TICKS`）
/// ⇒ AP 每次 tick 都在动 BSP 那条行，这是伪共享。拆行之类的量化过程见 ADR-024。
#[repr(C, align(64))]
struct FlagRow {
    /// 本 CPU 是否需要重调度。tick 置位，`preempt_point` 复位。
    need: AtomicBool,
    /// 本 CPU 观察到的 tick 数（BSP 经 I/O APIC、AP 经本地 APIC 定时器）。
    ticks: AtomicUsize,
    /// 本 CPU 的切换次数（也是 P1 的样本数）。
    switches: AtomicUsize,
    /// 填充：让上面三个字段所在的那条缓存行不与邻居共享
    _pad: [usize; 6],
}

static FLAGS: [FlagRow; crate::arch::x86_64::cpu::MAX_CPUS] = [const {
    FlagRow {
        need: AtomicBool::new(false),
        ticks: AtomicUsize::new(0),
        switches: AtomicUsize::new(0),
        _pad: [0; 6],
    }
}; crate::arch::x86_64::cpu::MAX_CPUS];

/// 抢占标志**按 CPU 放**。
///
/// 全局一份的故障形状是这样的：AP 的本地 tick 把标志置起来，BSP 下一次出中断时
/// 就白做一遍"帧在不在这条栈上"的检查并可能换人——一次与 BSP 无关的事件改变了 BSP 的调度。
/// 反过来（BSP 置位、AP 清位）会把 BSP 真正需要的重调度悄悄吃掉。两个方向都不能留。

/// P1：`save + pick + 发出 context_load` 这段的周期数。
/// **不含** `iretq` 本身与之后新任务第一条指令的取指/TLB 成本，边界写死在这里。
/// M3b-2b 起按 CPU 分行，并且切换路径一次都不读 LAPIC id（槽位由异常入口传进来）。
/// 读数变化的归因是四轮排除法做下来的（结论：被测区间里多读了三次 UC- 寄存器，
/// 拆掉之后 2536 → 735；顺带量到一次 `self_slot()` ≈600 周期），过程与数据在 ADR-024。
static P1_LAST: [AtomicU64; crate::arch::x86_64::cpu::MAX_CPUS] = [const { AtomicU64::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];
static P1_SUM: [AtomicU64; crate::arch::x86_64::cpu::MAX_CPUS] = [const { AtomicU64::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];
static P1_MIN: [AtomicU64; crate::arch::x86_64::cpu::MAX_CPUS] = [const { AtomicU64::new(u64::MAX) }; crate::arch::x86_64::cpu::MAX_CPUS];
static P1_MAX: [AtomicU64; crate::arch::x86_64::cpu::MAX_CPUS] = [const { AtomicU64::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];
/// 每个任务往自己的格子里加的计数：测试据此判断"确实轮转过"，而不是只切了一次。
/// 下标是**全局任务下标**（`gidx(cpu, slot)`），所以 BSP 的任务仍然落在 0..MAX_TASKS。
pub static WORK: [AtomicUsize; MAX_TASKS_TOTAL] = [const { AtomicUsize::new(0) }; MAX_TASKS_TOTAL];
static NEXT_ID: AtomicU32 = AtomicU32::new(1);
/// 换入用户任务时装 rsp0 的次数（= P1 区间里这一次额外写发生的次数）。
static RSP0_WRITES: AtomicU64 = AtomicU64::new(0);

pub fn rsp0_writes() -> u64 {
    RSP0_WRITES.load(Ordering::Relaxed)
}

#[inline]
fn rq(cpu: usize) -> RqLock {
    // SAFETY: `RQ` 是定长静态数组，调用方保证 cpu < MAX_CPUS（各入口都有检查）。
    let cell = &RQ[cpu];
    RqLock { cell, _g: cell.lock.lock() }
}

/// 本 CPU 的队列。
#[inline]
fn my_rq() -> RqLock {
    rq(crate::arch::x86_64::cpu::self_slot())
}

core::arch::global_asm!(
    r#"
    .text
    .code64
    // context_load(rdi = TrapFrame 低地址端, rsi = 本 CPU 的中断窗口是否开着)
    // —— 与 isr_common 的出口同构，差别只有一条：它永不返回。
    // 顺序必须是 trap.rs 里 TrapFrame 的字段顺序（cr2 最底，往上 r15..rax，再 vec/error_code，
    // 再 iretq 要的 rip/cs/rflags/rsp/ss）。两处对齐补丁不能省：
    //   add rsp,8   跳过 cr2（第 16 个压栈项，既不属于 iretq 也不属于 pop 序列）
    //   add rsp,16  跳过 vec + error_code
    // **第一件事是改写 rflags 的 IF 位**（ADR-021：IF 属于 CPU 不属于任务）：`iretq` 会把栈上
    // 那份 rflags 整个装回 CPU，连 IF 一起装。必须在**弹栈之前**改 [frame+160]，
    // 因为 rsi 会在 pop 序列里被覆盖掉。
    .global context_load
context_load:
    call if_patch
    mov rsp, rdi
    add rsp, 8
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16
    iretq

    // IF 位的改写单独成为一个可调用的例程，有两个理由：
    // 1) `context_load` 永不返回，那段位操作本来就没有任何测试能走到"关着窗口"那一支；
    //    拆出来之后用例可以直接调它，走的是**同一条指令序列**，不是复制一份逻辑。
    // 2) 偏移 160（= `TrapFrame::rflags`）是 asm 与 Rust 之间少数几处没有类型系统保护的接缝，
    //    写错的现场是"某个别的寄存器变成了别的值"，比 IF 位错更难查。
    // 只用 rdi/rsi 与标志位，不碰任何 GPR：`context_load` 紧接着要从帧里 pop 它们。
    .global if_patch
if_patch:
    test rsi, rsi
    jz .Lip_clear
    bts qword ptr [rdi + 160], 9
    ret
.Lip_clear:
    btr qword ptr [rdi + 160], 9
    ret

    // 量具自检用的额外 invlpg（bench-switch-load 注入）：见 sched::preempt_point
    .global p1_extra_flush
p1_extra_flush:
    invlpg [rdi]
    ret
"#
);

extern "C" {
    fn context_load(frame: u64, if_open: u64) -> !;
    /// 只改写 `[frame+160]` 的 bit9，其余 22 个字一个都不碰。用例直接调它，
    /// 因此"关着窗口换入"那条分支不再是写好了却没人走过的代码。
    pub fn if_patch(frame: u64, if_open: u64);
    fn p1_extra_flush(addr: u64);
}

// 合成首帧和放行前修改寄存器使用相同的 TrapFrame 字段序号（每格 u64）。
const RDI_WORD: usize = 10;
const RIP_WORD: usize = 18;

/// `TrapFrame::rflags` 相对帧底的偏移。写死一个常量比让 Rust 去 `offset_of!` 更危险，
/// 所以这里由 `TrapFrame` 的字段序算出来，并在 `t_if_belongs_to_cpu` 里断言它仍是 20 项。
const RFLAGS_OFF: usize = 20 * 8;
const RFLAGS_IF: u64 = 1 << 9;

pub fn current_id() -> usize {
    my_rq().current
}

/// 当前任务的 `(全局下标, Task::id)` 两格（P7 句柄的 owner）。
/// 只认槽号会让新任务继承死者的句柄：`spawn` 找 `Free` 槽而退出当场就标 Free（设计 §2.2）。
#[cfg(feature = "handles")]
pub fn current_identity() -> Option<(usize, u32)> {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    let gi = current_of(cpu);
    let slot = slot_of(gi);
    let s = rq(cpu);
    let t = &s.tasks[slot];
    if t.state == TaskState::Free {
        None
    } else {
        Some((gi, t.id))
    }
}

/// 当前任务的凭据 id（ADR-150）。`None` = 内核任务 / 还没授凭据。
///
/// **不返回"默认 root"**：没有凭据就是没有，调用方（38 号）据此回 `E_BAD_HANDLE`。
#[cfg(feature = "handles")]
pub fn current_cred() -> Option<crate::cred::CredId> {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    let gi = current_of(cpu);
    let slot = slot_of(gi);
    let s = rq(cpu);
    let t = &s.tasks[slot];
    if t.state == TaskState::Free {
        None
    } else {
        t.cred
    }
}

/// 给某个任务授凭据（装载器在建进程时调）。返回旧值便于回滚。
#[cfg(feature = "handles")]
pub fn set_cred(gidx: usize, id: Option<crate::cred::CredId>) -> Option<crate::cred::CredId> {
    if gidx >= MAX_TASKS_TOTAL {
        return None;
    }
    let cpu = cpu_of(gidx);
    let slot = slot_of(gidx);
    let mut s = rq(cpu);
    let old = s.tasks[slot].cred;
    s.tasks[slot].cred = id;
    old
}

/// 按**全局下标**查 `(gidx, Task::id)`。装载器用它把句柄授给"这个容器"，
/// 而不是授给正在跑验收的启动上下文——两者是不同任务，混了就等于没有归属。
#[cfg(feature = "handles")]
pub fn identity_of(gidx: usize) -> Option<(usize, u32)> {
    if gidx >= MAX_TASKS_TOTAL {
        return None;
    }
    let cpu = cpu_of(gidx);
    let slot = slot_of(gidx);
    let s = rq(cpu);
    let t = &s.tasks[slot];
    if t.state == TaskState::Free {
        None
    } else {
        Some((gidx, t.id))
    }
}

/// 某个 CPU 当前跑的任务（全局下标）。跨核用例用它证明"两个核各自跑各自队列里的任务"。
pub fn current_of(cpu: usize) -> usize {
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS {
        return 0;
    }
    // SAFETY: 只读，且读的是**别的 CPU 独占**的那条队列——这是一个无同步的快照读，
    // 用途仅限观测（判据只用它做"不等于"这种弱断言），不参与任何决策。
    // 这条不是可重用的接口：真要按它做调度决定，必须先有迁移锁。
    unsafe { (*RQ[cpu].data.get()).current }
}

/// (本 CPU 的切换次数, 本 CPU 的 tick 数, 可调度任务数)。
/// 前两个数**按 CPU 取**：把它们混成一个全局数，"BSP 换过 27 次人"和
/// "两个 CPU 各换过 13 次"就再也分不出来了。
pub fn stats() -> (usize, usize, usize) {
    let slot = crate::arch::x86_64::cpu::self_slot();
    (FLAGS[slot].switches.load(Ordering::Relaxed), FLAGS[slot].ticks.load(Ordering::Relaxed), tasks_active())
}

pub fn stats_of(slot: usize) -> (usize, usize) {
    if slot >= crate::arch::x86_64::cpu::MAX_CPUS {
        return (0, 0);
    }
    (FLAGS[slot].switches.load(Ordering::Relaxed), FLAGS[slot].ticks.load(Ordering::Relaxed))
}

static SWITCHES_FOR: [AtomicUsize; crate::arch::x86_64::cpu::MAX_CPUS] = [const { AtomicUsize::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];

/// 所有 CPU 上"还能被调度"的任务数之和（跨核快照，只用于日志与判据）。
pub fn tasks_active() -> usize {
    // `Blocked` 不在集合里（它既不是 Runnable 也不是 Running）——这不是"任务消失了"，
    // 是它正在等；idle 也被排除（它不是工作）。两条都由 ADR-051/053 明确要求写明。
    (0..MAX_TASKS_TOTAL)
        .filter(|&i| {
            // idle 不是"工作"：把它算进去会让 active_left 一类读数凭空 +1（ADR-051 决策 4）
            i != idle_of(cpu_of(i))
                && matches!(state_of(i), TaskState::Runnable | TaskState::Running)
        })
        .count()
}

/// P1 的 **BSP** 读数：`(样本数, mean, min, max)`。样本数取本 CPU 的切换计数，
/// 与那张 per-CPU 表同源，不会出现"分母来自四个核、分子来自一个核"。
/// 手册 §12.4.1 与 `tools/aurora.py bench` 的解析格式从这个形状来，所以不改成跨 CPU 汇总；
/// 各核分别走 `p1_stats_all()`，日志里单独打一行。
pub fn p1_stats() -> (u64, u64, u64, u64) {
    p1_stats_of(crate::arch::x86_64::cpu::BSP_SLOT)
}

pub fn p1_stats_of(slot: usize) -> (u64, u64, u64, u64) {
    if slot >= crate::arch::x86_64::cpu::MAX_CPUS {
        return (0, 0, 0, 0);
    }
    let n = FLAGS[slot].switches.load(Ordering::Relaxed) as u64;
    (
        n,
        if n == 0 { 0 } else { P1_SUM[slot].load(Ordering::Relaxed) / n },
        if n == 0 { 0 } else { P1_MIN[slot].load(Ordering::Relaxed) },
        P1_MAX[slot].load(Ordering::Relaxed),
    )
}

/// 每个 CPU 的 P1 读数（只列真有样本的那些）。
pub fn p1_with_samples() -> alloc::vec::Vec<(usize, u64, u64, u64, u64)> {
    let mut out = alloc::vec::Vec::new();
    for s in 0..crate::arch::x86_64::cpu::MAX_CPUS {
        let (n, mean, min, max) = p1_stats_of(s);
        if n > 0 {
            out.push((s, n, mean, min, max));
        }
    }
    out
}


/// 定时器中断里只做两件事：计数 + 给自己那个 CPU 置标志。真正的换栈在异常出口做。
pub fn mark_tick() {
    let slot = crate::arch::x86_64::cpu::self_slot();
    FLAGS[slot].ticks.fetch_add(1, Ordering::Relaxed);
    FLAGS[slot].need.store(true, Ordering::Release);
}

/// 每个 CPU 收到 resched IPI 并立牌的次数（P4c 的见证读数）。
static RESCHED_MARKS: [core::sync::atomic::AtomicU64; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { core::sync::atomic::AtomicU64::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];
static RESCHED_IPI_FAIL: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 收到 resched IPI 时立本 CPU 的 need 牌，并记一次见证读数。
fn mark_need_self() {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    if cpu < crate::arch::x86_64::cpu::MAX_CPUS {
        RESCHED_MARKS[cpu].fetch_add(1, Ordering::Relaxed);
    }
    mark_need(cpu);
}

/// 该 CPU 收到并立牌的次数（跨核用例用它证明 IPI 真的到了）。
pub fn resched_marks(cpu: usize) -> u64 {
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS { return 0; }
    RESCHED_MARKS[cpu].load(Ordering::Relaxed)
}

/// resched IPI 发送失败次数。失败**不丢唤醒**：目标任务的状态已经是 Runnable，
/// 只是要等它自己的下一次 tick 才被选上，所以这里只计数不升 L4（与 shootdown 不同——
/// 那边收不齐回执就需要升 L4，因为正确性依赖回执）。
pub fn resched_ipi_fail() -> u64 { RESCHED_IPI_FAIL.load(Ordering::Relaxed) }

/// 向某个 CPU 发 resched IPI，让它尽快重新调度（ADR-055，P4c）。
pub fn request_resched(cpu: usize) -> bool {
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS || !crate::arch::x86_64::cpu::is_online(cpu) {
        return false;
    }
    let Some(_id) = crate::arch::x86_64::cpu::lapic_id_of(cpu) else { return false };
    // 注入（欠账⑦ / ADR-062）：健康 QEMU 上 IPI 从不失败，resched_ipi_fail() 恒 0、没人能
    // 证明它会咬。这条构建在**记账点**强制走 Err 分支（与真失败同一条处置：计数 + 返回 false），
    // 验证计数真的涨、且失败不丢唤醒。注入放这里而不是 send_ipi_to：那里是 apic.rs，
    // check-vector-table 会把任何 `vector == VEC_*` 的提前 return 误读成"不发 EOI 的分支"。
    #[cfg(feature = "fault-resched-ipi")]
    let sent: Result<(), crate::arch::x86_64::apic::ApicError> = Err(crate::arch::x86_64::apic::ApicError::MapFailed);
    #[cfg(not(feature = "fault-resched-ipi"))]
    let sent = crate::arch::x86_64::apic::send_ipi_to(_id, trap::VEC_RESCHED_IPI as u32);
    match sent {
        Ok(()) => true,
        Err(_) => { RESCHED_IPI_FAIL.fetch_add(1, Ordering::Relaxed); false }
    }
}

/// `current_id` 的**不取锁**版本（P7a）：只读快照，供故障/崩溃路径用。
/// 它不参与调度决定，所以弱读是合法的（与 `current_of` 同一条论证）。
fn current_id_no_lock() -> usize {
    current_of(crate::arch::x86_64::cpu::self_slot())
}

/// 把调度器实现装进 `sync` 的等待回调表（ADR-053 决策 1 的反转）。
/// `sync` 因此不引用 `sched`，依赖方向不变、环 A 不动。启动期装一次，之后只读。
/// 把 `proc_id_of` 交给 `capability`（ADR-191）。
///
/// 与 `install_wait_ops` 同一模式：**避免 `capability -> sched` 的反向边**。
/// 那个反向边会形成新的强连通分量 `[capability, sched]`（门禁当场红）。
pub fn install_as_of_task() {
    crate::mm::install_as_of_task(current_as_slot);
}

#[cfg(feature = "handles")]
pub fn install_proc_of() {
    // **一致性断言**：`capability` 侧用 `u16::MAX` 当「没有进程」的哨兵，
    // 它必须等于 `NO_PROC`。这里断言一次，改一边不改另一边会当场崩。
    const _: () = assert!(crate::proc::NO_PROC == u16::MAX);
    crate::handle::install_proc_of(proc_id_of);
}

pub fn install_wait_ops() {
    // 阻塞者总是当前任务，所以 ops 传来的下标只作校验用，实际改的是 current
    fn block_for_wait(_task: usize, token: crate::sync::WaitToken) -> bool {
        block_current(token)
    }
    crate::sync::install_wait_ops(crate::sync::WaitOps {
        current: current_id,
        block: block_for_wait,
        wake: wake_task,
        yield_now: yield_now,
        timer_add: timer_add_for_wait,
        timer_del: timer_del_for_wait,
        interrupted: wait_interrupted,
    });
}

/// 给等待者注册到期项（P6b）。**由 `sync` 在持 WAITQ(5) 时调用**，这里取 TIMER(6)：
/// 方向 5→6 合法（lock-order.md）。token 与等待槽共用，所以两种唤醒谁先都认。
fn timer_add_for_wait(task: usize, token: crate::sync::WaitToken, deadline: u64) -> bool {
    let cpu = cpu_of(task);
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS {
        return false;
    }
    let mut g = WHEELS[cpu].lock();
    let w = g.get();
    let Some(slot) = w.slots.iter().position(|e| !e.used) else {
        return false;
    };
    w.slots[slot] = TimerEntry { used: true, deadline, task, token };
    w.registered += 1;
    true
}

/// 取消到期项；返回 true 表示它当时还挂着（即不是定时器叫醒的）。
fn timer_del_for_wait(task: usize, token: crate::sync::WaitToken) -> bool {
    let cpu = cpu_of(task);
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS {
        return false;
    }
    let mut g = WHEELS[cpu].lock();
    let w = g.get();
    for e in w.slots.iter_mut() {
        if e.used && e.task == task && e.token == token {
            e.used = false;
            return true;
        }
    }
    false
}

/// 把**当前任务**标成阻塞（ADR-053 P4a）。只改状态、**不让出**——
/// 调用方要在放掉队列锁之后自己 `yield_now()`，因为持锁切走会让 guard 在阻塞期间
/// 一直不释放（ADR-053 决策 2 修正了 ADR-047 的措辞）。
/// 返回 false 表示当前上下文不是可运行任务（没登记/已 Done），调用方不该再让出。
pub fn block_current(token: WaitTok) -> bool {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    let mut s = rq(cpu);
    let me = s.current;
    // ADR-870/871：任意未屏蔽的待处理信号已挂起时不允许再睡下去。阻塞循环被唤醒后
    // 会回到这里，返回 false 让 wait_while/sleep_until/wait_for_* 退出内核态，
    // 出口 deliver 执行投递/默认动作；可中断等待由 WaitOps::interrupted 判成 EINTR。
    if wait_interrupted(me) {
        return false;
    }
    let sl = slot_of(me);
    if !matches!(s.tasks[sl].state, TaskState::Running | TaskState::Runnable) {
        return false;
    }
    s.tasks[sl].state = TaskState::Blocked(token);
    wake_clear(&mut s, sl);
    true
}

/// 把**别的**任务标成阻塞（P5c-3a，使用者裁决的方案 B）。
///
/// 为什么要有这一条：`thread_create`（15 号）把新线程建出来就必须**停住它**，
/// 直到 `process_start`（16 号）把 `StartupInfo` 回填完（D2 要求子线程看到的是填好的表）。
/// 已有的 `block_current` 只能停"自己"，而刚 spawn 的任务不是当前任务。
///
/// 复用 `Blocked(token)` 而不是给 `Task` 加一个 `parked` 标志：状态机、picker 的跳过、
/// `wake_task` 的世代核对、以及 ADR-061 那条"杀阻塞任务要摘两份注册"全都已经实测过；
/// 加标志位要同时动 pick/terminate/收尾扫描三处判据。
/// **这里不给 token 注册任何等待队列项**（它不等事件，只等 16 号），
/// 所以 terminate 路径上那两句摘链天然是无效操作，也不会漏出"格数"来。
pub fn block_task(gidx: usize, token: crate::sync::WaitToken) -> bool {
    if gidx >= MAX_TASKS_TOTAL {
        return false;
    }
    let cpu = cpu_of(gidx);
    let mut s = rq(cpu);
    let sl = slot_of(gidx);
    // 只停 Runnable：正在 CPU 上的该用 `block_current`（它还要负责让出），
    // Done/Free/Blocked 都不该被这条路径改写。
    if s.tasks[sl].state != TaskState::Runnable || current_of(cpu) == gidx {
        return false;
    }
    s.tasks[sl].state = TaskState::Blocked(token);
    wake_clear(&mut s, sl);
    true
}

/// 作业控制停止态的保留队列号（ADR-876）：与 `TIMER_QID = u8::MAX`、`TASK_QID` 同一手法，
/// 只出现在 `Blocked(token)` 的 token 里，不注册任何等待队列项。
const STOP_QID: u8 = u8::MAX - 2;
const STOP_TOKEN: WaitTok = WaitTok { queue: STOP_QID, seq: 0 };

/// ADR-876：把**当前任务**置入作业控制停止态（`Blocked(STOP_TOKEN)`）并立重调度牌。
///
/// 不走 `block_current`：后者在存在未屏蔽待处理信号时拒绝入睡，而 `deliver` 在消费掉
/// Stop 信号之后调用这里，仍可能有其它普通信号 pending；停止点必须仍然生效。
/// 状态机/回收/`wake_blocked_task` 复用既有 `Blocked(token)`，不新增 `TaskState` 分支。
pub fn stop_current() -> bool {
    let cpu = this_cpu();
    let moved = {
        let mut s = rq(cpu);
        let me = s.current;
        let sl = slot_of(me);
        if !matches!(s.tasks[sl].state, TaskState::Running | TaskState::Runnable) {
            false
        } else {
            s.tasks[sl].state = TaskState::Blocked(STOP_TOKEN);
            wake_clear(&mut s, sl);
            true
        }
    };
    if moved {
        mark_need(cpu);
    }
    moved
}

/// ADR-876：目标是否正停在作业控制停止态（`Blocked(STOP_TOKEN)`）。
pub fn is_stopped(gidx: usize) -> bool {
    if gidx >= MAX_TASKS_TOTAL {
        return false;
    }
    matches!(state_of(gidx), TaskState::Blocked(t) if t == STOP_TOKEN)
}

/// ADR-876：SIGCONT 继续一个停在停止态的任务；只接受 `STOP_TOKEN`，
/// 不会误解锁普通等待（其它 `Blocked(token)` 原样不动）。
pub fn continue_stopped(gidx: usize) -> bool {
    wake_task(gidx, STOP_TOKEN)
}

/// 唤醒一个阻塞任务（P4a：立目标 CPU 的 need 牌；跨核 IPI 在 P4c）。
/// **只有**目标槽确实是 `Blocked` 且世代号匹配时才转移，否则返回 false：
/// 陈旧 wake、唤醒一个已 Free/Done 的槽、或 token 对不上，都必须是无效操作，
/// 否则会把一个新任务误当成旧等待者放出去（ADR-053 决策 4）。
pub fn wake_task(gidx: usize, token: WaitTok) -> bool {
    if gidx >= MAX_TASKS_TOTAL {
        return false;
    }
    let cpu = cpu_of(gidx);
    let moved = {
        let mut s = rq(cpu);
        let sl = slot_of(gidx);
        match s.tasks[sl].state {
            TaskState::Blocked(t) if t == token => {
                s.tasks[sl].state = TaskState::Runnable;
                wake_mark(&mut s, sl);
                true
            }
            _ => false,
        }
    };
    if moved {
        mark_need(cpu);
        // 跨核：牌已经立了，但目标 CPU 可能正在自旋/hlt，要一发 IPI 让它立刻看牌
        if cpu != this_cpu() {
            let _ = request_resched(cpu);
        }
    }
    moved
}

/// 当前 CPU 槽号；只在这里封装，避免 sched->arch 环内站点数随新函数重复计数。
fn this_cpu() -> usize {
    crate::arch::x86_64::cpu::self_slot()
}

/// ADR-872：给 `sync::WaitOps` 与 `block_current` 共用的可中断判据。
/// 固定成一个本地函数，既避免同一模块路径站点重复计数，也保证两处判定同口径。
fn wait_interrupted(task: usize) -> bool {
    crate::sched::signal::interrupt_pending(task)
}

/// ADR-873/878：子进程进入终止态后给父进程投递 SIGCHLD（只在父进程槽世代仍匹配时）。
///
/// 调用前提：**不得持有 RUNQ/VMM/等待队列锁**（`proc_thread_exited` 自己仍保持锁外原子写，
/// 通知动作由调用方在放掉 RUNQ 之后调这里）。ADR-878 精确选择目标线程：
/// 只考虑属于该父 pid、仍活跃且未停在作业控制停止态（`Blocked(STOP_TOKEN)`）的线程；
/// 评分依次为「有 handler+未屏蔽+阻塞等待」0、「有 handler+未屏蔽」1、「有 handler 但被
/// 屏蔽」2、「无 handler+未屏蔽」3、「无 handler 且被屏蔽」4；同分取最小全局任务号。
/// 命中后先把子进程 pid/退出码写入该任务的 `siginfo` 记录，再 `raise(17)` 置位。
fn notify_child_exit(parent: Option<crate::proc::ChildExit>) {
    let Some(ev) = parent else { return; };
    if ev.parent_pid == crate::proc::NO_PROC
        || ev.parent_gen == 0
        || !crate::proc::proc_live(ev.parent_pid, ev.parent_gen)
    {
        return;
    }
    let bit = 1u32 << (signal::SIGCHLD - 1);
    let mut best: Option<(u8, usize)> = None;
    for gi in 0..MAX_TASKS_TOTAL {
        if proc_id_of(gi) != ev.parent_pid {
            continue;
        }
        let waiting = match state_of(gi) {
            TaskState::Running | TaskState::Runnable => false,
            TaskState::Blocked(t) if t != STOP_TOKEN => true,
            _ => continue,
        };
        let has_handler = signal::handler_of(gi, signal::SIGCHLD) != 0;
        let unblocked = signal::mask_of(gi) & bit == 0;
        let score = match (has_handler, unblocked, waiting) {
            (true, true, true) => 0u8,
            (true, true, false) => 1,
            (true, false, _) => 2,
            (false, true, _) => 3,
            (false, false, _) => 4,
        };
        if best.map_or(true, |(bs, bgi)| score < bs || (score == bs && gi < bgi)) {
            best = Some((score, gi));
        }
    }
    if let Some((_, gi)) = best {
        let _ = signal::stash_child_exit_ex(gi, ev.child_pid, ev.exit_code, ev.dumped);
        let _ = signal::raise(gi, signal::SIGCHLD);
    }
}

/// 当前 TSC 读数（ADR-870）：给 wait_for_task 等共用，保持 time 站点数不增。
fn now_cycles() -> u64 {
    crate::tsc::now()
}

/// 唤醒一个即将被 SIGKILL 收掉的阻塞任务（ADR-870）。
///
/// 与 `wake_task` 的差别只在入口条件：信号唤醒不知道目标在等哪张队列的哪个 token，
/// 而 SIGKILL 不可屏蔽、不可捕获、必杀，任何 `Blocked(token)` 都必须转 `Runnable`
/// 回到返回路径执行默认动作。等待链/定时器项不在这里摘：目标恢复后由
/// `wait_while*`、`sleep_until`、`wait_for_task/proc` 自己按 token 清理；若调用方
/// 走终止回退，`terminate_task` 或调用方负责按原 token 摘链。
pub fn wake_blocked_task(gidx: usize) -> bool {
    if gidx >= MAX_TASKS_TOTAL {
        return false;
    }
    let cpu = cpu_of(gidx);
    let moved = {
        let mut s = rq(cpu);
        let sl = slot_of(gidx);
        if matches!(s.tasks[sl].state, TaskState::Blocked(_)) {
            // 16 号拒绝后，18 号会先撤父任务持有的入口页。尚未运行的用户线程
            // 首次换入直接 iretq，没有可供 deliver 处理 SIGKILL 的旧中断出口。
            // 让它只进入各 AS 共有的落脚页，下一次用户态中断仍由 deliver 收尾。
            #[cfg(feature = "handles")]
            if s.tasks[sl].user && s.tasks[sl].runs == 0 && signal::kill_pending(gidx)
                && !write_blocked_register(&s.tasks[sl], StartRegister::KillLanding) {
                return false;
            }
            s.tasks[sl].state = TaskState::Runnable;
            wake_mark(&mut s, sl);
            true
        } else {
            false
        }
    };
    if moved {
        mark_need(cpu);
        if cpu != this_cpu() {
            let _ = request_resched(cpu);
        }
    }
    moved
}

/// 主动让出：立牌 + 自陷 resched 向量（ADR-049，P3a）。
///
/// 为什么用自陷而不是直接调 `preempt_point`：那个函数的契约要求**异常帧就在当前任务
/// 栈上**，而普通内核上下文没有帧。`int 0xF0` 让硬件压帧，于是既有的
/// `isr_common → preempt_point` 原样可用，不需要第二套切换机制。
/// `int` 不受 IF 影响 ⇒ **关着窗口也能让出**，这正是 `loads_closed` 缺的触发源。
/// 门是中断门（不是陷阱门），所以硬件进来时清 IF、`iretq` 时按保存的 rflags 还原，
/// 窗口状态不会被这次让出改掉（ADR-021：IF 属于 CPU）。
pub fn yield_now() {
    mark_need(crate::arch::x86_64::cpu::self_slot());
    // SAFETY: `int` 会压栈并进入本 CPU 的同步入口，所以**不能**声明 nostack/nomem；
    // 向量 0xF0 的门是 DPL0、已装建帧桩（`STUB_NOERR 240`），处理侧只计数不发 EOI，
    // `iretq` 回到这里继续执行。前提：调用者是一个已登记的任务（帧要落在它的内核栈上），
    // 由 `preempt_point` 的"帧在不在这条栈上"那道检查兜住——不满足时它只是不换人。
    unsafe { core::arch::asm!("int {}", const crate::arch::x86_64::trap::VEC_RESCHED) };
}

/// 让本 CPU 在**下一次出中断时**换人。`mark_tick` 也立这块牌，但它同时把 tick 数加一——
/// 那是"发生过一次时钟"的记录，不该被别的理由借用（借用的后果是 P5/`ticks` 的数
/// 与真实 tick 数对不上，而那条"两台仪器数到同一个数"的判据就废了）。
/// 现在唯一的另一个用户是 `user::park_current`：任务被判死刑，必须当场换下去。
pub fn mark_need(slot: usize) {
    if slot < crate::arch::x86_64::cpu::MAX_CPUS {
        FLAGS[slot].need.store(true, Ordering::Release);
    }
}

/// 本 CPU 的 tick 数（AP 也数得出来，供跨核用例读）。
pub fn ticks_of(slot: usize) -> usize {
    if slot >= crate::arch::x86_64::cpu::MAX_CPUS {
        return 0;
    }
    FLAGS[slot].ticks.load(Ordering::Relaxed)
}

/// ADR-021 的读数：换入时按窗口状态改写 IF 的各发生了多少次。
/// 两条都必须非 0 才算这条规则真的在跑——只有 open 没有 closed，说明窗口从来没关过，
/// 也就等于没测到"关掉之后换入的人不能带 IF"。
static IF_LOADS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// ADR-893 S2.5b：每任务 FS 基址（TLS）。换出时从 live MSR 存入，换入时写回；
/// 槽释放清零（防复用泄漏）。内核任务恒 0（内核不用 FS，per-CPU 走 GS）。
static FS_BASE: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];

pub fn if_loads() -> (usize, usize) {
    (IF_LOADS[0].load(Ordering::Relaxed), IF_LOADS[1].load(Ordering::Relaxed))
}

/// 某个任务当前存的异常帧里 IF 位的状态。None = 这个任务还没有异常帧。
/// 用例用它把 ADR-021 变成一次读数，而不是我的一句话。
/// §220：换入点探针（定义见 `preempt_point` 里的写入处）。`#[used]` 防链接器回收
/// （§216 踩过：无调用者的静态量会被当死代码删掉，宿主机就"符号找不到 ⇒ 整段不读"）。
#[used]
static SWITCH_PROBE: [core::sync::atomic::AtomicU64; 8] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 8];

/// 读 `SWITCH_PROBE` 的只读快照（§488）。
///
/// ## 为什么需要它（一个量具把自己证伪了）
///
/// §487 想在窗口结束时问「探针被换入过几次」，用的是 `runs_of(t)`。
/// 那个读数在成功跑和失败跑里**都是 0** —— 于是当时判成「探针没被调度」。
/// **那个判断是错的**：`reap()` 把槽标 `Free` 时会把 `runs` 清零
/// （`mod.rs:528`），而窗口结束时探针通常已被回收 ⇒ **`runs_of` 必然读到 0**。
/// 那个量具**只能读出 0**，它证明不了任何东西。
///
/// `SWITCH_PROBE` 不在槽里，`reap` 不清它 ⇒ 它记的「最后一次换入的 gidx」
/// 才是能回答「窗口里最后换进来的是谁」的量。
pub fn switch_probe(slot: usize) -> u64 {
    if slot >= 8 {
        return 0;
    }
    SWITCH_PROBE[slot].load(Ordering::Relaxed)
}

pub fn frame_if_bit(slot_task: usize) -> Option<bool> {
    frame_rflags_of(slot_task).map(|f| f & RFLAGS_IF != 0)
}

/// 读某个任务当前存的异常帧里的 rflags（0 = 还没保存过帧）。
/// 用例靠它验证"帧里的 IF 位 == 该 CPU 的窗口状态"，而不是听我说。
pub fn frame_rflags_of(task: usize) -> Option<u64> {
    let f = task_frame(task)?;
    if f == 0 {
        return None;
    }
    // SAFETY: frame 落在该任务自己的栈上（preempt_point 已按栈边界校验过），
    // rflags 是第 20 项；本函数只在读侧，不改变任何状态。
    Some(unsafe { core::ptr::read_volatile((f as usize + RFLAGS_OFF) as *const u64) })
}

/// 第 i 个任务名下**还牵着几条映射**。排查回收用的独立证人：
/// "槽位是 Free"不等于"资源回去了"——上一版的现场就是这两件事同时成立、却还漏着 3 条保留。
pub fn owned_of(i: usize) -> usize {
    if i >= MAX_TASKS_TOTAL {
        return 0;
    }
    // SAFETY: 只读快照，理由同 `current_of`
    unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].owned.count() }
}

/// 某个任务当前的续跑点（全局下标）。**None = 读不到帧**：槽位下标越界、
/// 槽位已 `Free`、或 `frame` 这一格是 0（启动上下文就从来没存过帧）。
/// `pub` 的唯一额外理由是 M4-1 的用例：`iretq` 那五个字段没有类型系统保护，
/// 用例要在**换入之前**把内存里的真值读回来对着看（见 main.rs 的 `user: ... frame=`）。
///
/// **2026-12-13（ADR-756）**：这里原先无条件 `Some(frame)`，于是"槽位刚被回收"
/// 与"有帧"在类型上不可分：`terminate_task` 把 `frame` 清零（:544）之后，
/// 用例拿到的 `Some(0)` 就是一个**合法解包、非法解引用**的地址，`read_volatile`
/// 当场 `#PF cr2=0x0 err=0x0 cpu_cpl=0`。全量日志里这个签名 14 次、寄存器脚印
/// 逐字相同（`rax=0x0 rbx=0x3`），全部落在"被杀的任务帧"这一格上。
/// 同一个判据 `frame_rflags_of` 早已自己补了 `f == 0 ⇒ None`，现在把它提到契约层：
/// **0 不是帧地址**，谁要读帧都必须先过这一关。
pub fn task_frame(task: usize) -> Option<u64> {
    if task >= MAX_TASKS_TOTAL {
        return None;
    }
    // SAFETY: 只读快照，理由同 `current_of`
    let (state, frame) = unsafe {
        let t = &(*RQ[cpu_of(task)].data.get()).tasks[slot_of(task)];
        (t.state, t.frame)
    };
    #[cfg(feature = "fault-frame-keep-zero")]
    {
        // 负样本（ADR-756 §5 补记）：**契约灌回旧行为**——下标在界内就无条件
        // `Some(frame)`，`Free`/0 也当合法帧递出去，其余一字不改。
        // 证人是 `t_user_roundtrip` 的 `bad_frame_gone`：被杀槽的 0 被当帧 ⇒ 必 false。
        let _ = state;
        Some(frame)
    }
    #[cfg(not(feature = "fault-frame-keep-zero"))]
    {
        if state == TaskState::Free || frame == 0 {
            return None;
        }
        Some(frame)
    }
}

/// 把当前上下文登记为任务 0（启动上下文）。
pub fn init_boot_task() {
    let (lo, hi) = mm::boot_stack_range();
    let cpu = crate::arch::x86_64::cpu::self_slot();
    // 旧槽里的 owned 袋不能在持 RUNQ 时被整体赋值析构：袋里可能有 `Mapping`，
    // 其 Drop 要取 VMM 并等 shootdown 回执——ADR-047 决策 2 明令禁止在 RUNQ 内做这一步
    // （t_syncprobe 入口/各用例重置启动上下文时都会走到这里）。先把旧 Task 换出来，
    // 放掉 RUNQ 之后再 drop。
    let old = {
        let mut s = rq(cpu);
        // **这一格要带过来**（ADR-760 第四十片）。本函数被 78 处用例调用 —— 每条要换人的
        // 用例结束都把启动上下文重新登记一遍 —— 而下面那个字面量是**整体覆盖**。
        // 于是"关于这条栈的历史"（今天就是 `filled`）会被清回初值：16 条用例因此把基线
        // 标志清掉，水位读数从 29,920 掉回 17,080，且掉得毫无征兆。
        // 栈还是同一条栈（`boot_stack_range` 在第三十四片换栈之后就是常量），历史必须跟过来。
        let filled = s.tasks[0].filled;
        wake_clear(&mut s, 0);
        let old = core::mem::replace(&mut s.tasks[0], Task {
            id: 0,
            frame: 0,
            kstack_lo: lo,
            kstack_hi: hi,
            kstack_top: hi - 16,
            stack_lo: lo,
            stack_hi: hi,
            // 第三十四片之后启动栈换了：第一页不映射，所以"上一格"是**真的 guard page**。
            // 没换成功时（分配失败退回 `.bss`）仍然是 false —— 这个字段要如实反映现场，
            // 不能因为"设计上应该有几页保护"就写死 true。
            guarded: mm::boot_stack_guarded(),
            filled,
            state: TaskState::Running,
            user: false,
            xsave_pa: 0,
            xsave_pages: 0,
            resident: true, // 每 CPU 的启动/空闲上下文：设计上不退出（名单见 Task::resident）
            never_ran: false, // 启动上下文已经在跑，不是首次
            held: false,
            proc_id: crate::proc::NO_PROC,
            as_slot: NO_ASPACE,
            #[cfg(feature = "handles")]
            cred: None,
            as_pml4: 0,
            on_cpu: cpu as u8,
            runs: 1,
            left_tsc: 0,
            switch_tsc: 0,
            busy_tsc: 0,
            // 启动上下文跑在 `.bss` 的静态数组上，没有 `Mapping` 要它持有
            owned: OwnedSet::new(),
        });
        s.current = gidx(cpu, 0);
        old
    };
    drop(old);
}

/// 把一个 CPU 的当前上下文登记为它自己队列里的任务 0（AP 的空闲上下文）。
///
/// 为什么不能沿用 `init_boot_task`：那个函数用 `mm::boot_stack_range()` 拿栈边界，
/// 那是 **BSP 的 `.bss` 启动栈**。AP 跑在自己那条由 VMM 建的带 guard 的栈上，
/// 边界不同。栈边界搞错的后果不是崩溃而是**永远不换人**：
/// `preempt_point` 的"帧在不在这条栈上"那道检查会一直判否，然后白倒一次标志。
pub fn init_idle_task(stack_lo: u64, stack_hi: u64, guarded: bool) {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    let mut s = rq(cpu);
    wake_clear(&mut s, 0);
    s.tasks[0] = Task {
        id: 0,
        frame: 0,
        kstack_lo: stack_lo,
        kstack_hi: stack_hi,
        kstack_top: stack_hi - 16,
        stack_lo,
        stack_hi,
        guarded,
        filled: false, // AP 的 idle 栈不填哨兵：量不出来就报"未覆盖"，不假装
        state: TaskState::Running,
        user: false,
        xsave_pa: 0,
        xsave_pages: 0,
        resident: true, // 每 CPU 的启动/空闲上下文：设计上不退出（名单见 Task::resident）
        never_ran: false, // 启动上下文已经在跑，不是首次
        held: false,
        proc_id: crate::proc::NO_PROC,
        as_slot: NO_ASPACE,
        #[cfg(feature = "handles")]
        cred: None,
        as_pml4: 0,
        on_cpu: cpu as u8,
        runs: 1,
        left_tsc: 0,
        switch_tsc: 0,
        busy_tsc: 0,
        // AP 空闲上下文的栈由 `smp` 为**这个 CPU** 建，终身持有：不能挂到任务上，
        // 否则任务被换下时会被 `reap` 解映射，把一个还在用的 CPU 栈抽掉。
        owned: OwnedSet::new(),
    };
    s.current = gidx(cpu, 0);
}

/// P3b-2：每 CPU 的兜底 idle 栈。**静态**持有，不挂到任务名下（`owned` 为空）——
/// 否则它被换下时 `reap` 会把一条还在用的 CPU 栈解映射（`init_idle_task` 的注释已写明这条）。
/// 放 .bss 而不是走分配器：idle 必须在堆/VA 保留表耗尽时仍然存在，它是最后的兜底。
///
/// 2026-12-29：8 KiB 不够。debug 构建下 idle 栈上发生中断/抢占时栈用量跨过 8 KiB 底边，
/// 写进紧邻的 `EXIT_CODES`，继续向下踩到 `acpi::SUMMARY`（状态字节变成 0x40，此后
/// `sysctl` 原子量与 ACPI 判据成片失败）。静态数组没有 guard 页，溢出是静默的，
/// 所以把每 CPU 兜底栈抬到 32 KiB。
const IDLE_STACK_BYTES: usize = 32768;
#[repr(C, align(16))]
struct IdleStack([u8; IDLE_STACK_BYTES]);
// 必须用 `UnsafeCell` 包起来：裸的 `[const { IdleStack([0; N]) }; N]` 被 LLVM 当成
// 编译期常量放进了 **.rodata**（实测 `llvm-objdump -t` 显示段名 .rodata），
// 于是往里写帧当场 #PF(err=0x3，写只读页)。UnsafeCell 表达内部可变性，落到可写段。
#[repr(C, align(16))]
struct IdleStackCell(core::cell::UnsafeCell<IdleStack>);
// SAFETY: 每个 CPU 只碰 `IDLE_STACKS[自己那格]`（索引取自 `cpu::self_slot()`），
// 而写帧只发生在 `init_idle` 持本 CPU 队列锁、IF=0 的那一次；此后这块内存只由
// 该 CPU 上的 idle 任务自己当栈用。与 `QueueCell` 同一条论证形状。
unsafe impl Sync for IdleStackCell {}
static IDLE_STACKS: [IdleStackCell; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { IdleStackCell(core::cell::UnsafeCell::new(IdleStack([0; IDLE_STACK_BYTES]))) };
        crate::arch::x86_64::cpu::MAX_CPUS];
/// 每个 CPU 的 idle 全局下标；`usize::MAX` = 还没登记。
static IDLE_GIDX: [core::sync::atomic::AtomicUsize; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { core::sync::atomic::AtomicUsize::new(usize::MAX) }; crate::arch::x86_64::cpu::MAX_CPUS];

/// 本 CPU 的兜底 idle 下标；`usize::MAX` 表示没有（那时 `pick_next` 仍退回旧行为）。
pub fn idle_of(cpu: usize) -> usize {
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS {
        return usize::MAX;
    }
    IDLE_GIDX[cpu].load(Ordering::Relaxed)
}

/// idle 的入口：开窗口后 `hlt` 等中断（P5/ADR-057）。
/// 它只在"没有别的可运行任务"时才会被选中（见 `pick_next` 的两遍扫描）。
fn idle_entry() -> ! {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    // 自己开窗口、**永不关**：本任务不退出，与 AP 空闲上下文（smp 步骤 8/9）同一形状。
    // 不用 `with_interrupts`：它是"这次调用期间开着"的语义，最外层返回时照样倒牌
    // （ADR-068 只把**嵌套**改成计数，没改非嵌套的收场），而本任务的窗口是常驻的，
    // 属 ADR-068 决策 3 的裸接口一侧。牌开着，换入的下个任务按 ADR-021
    // 由 `context_load` 供 IF，语义不变。
    loop {
        // **每次 hlt 前都要重新开窗口**，不能只在入口开一次：牌是 per-CPU 的，
        // 别的代码（`with_interrupts` 最外层返回时一律把牌置 false，ADR-068 没改这一侧）
        // 会在 idle 不在 CPU 上时关掉它，而换回来时 `context_load` 按牌供 IF ⇒ IF=0 的
        // hlt 永远醒不来。
        // 实测：P6b 的用例调了 `apic::wait_ticks`（内部 with_interrupts）之后，
        // BSP 就停在 idle_entry 里 HLT=1 而 RFL=0x7（IF=0），整机静默。
        crate::arch::x86_64::apic::open_cpu_window(cpu);
        // P6a：有等待者 armed 时**不能 hlt**——用例常常停表跑，没有中断会来叫醒 idle，
        // 而等待时限只在 task_wake_tick 里检查 ⇒ hlt 睡死就是整机挂死（本轮实测 HANG）。
        // 这里改成转一圈再查，上限就是那个等待时限；没有等待者时行为与原来逐字相同。
        let (armed, woke) = task_wake_tick();
        if woke {
            // 有任务刚被叫成 Runnable：即使停表、没有 tick 来抢占 idle，也必须主动
            // 走一次调度把 CPU 让给它（grind #6 t_syncprobe HANG 的停表形态）。
            yield_now();
            continue;
        }
        if armed {
            continue;
        }
        // **下半部**（ADR-204）：有活干就立刻再转一圈，不 `hlt`。
        //
        // 位置在 `hlt` **之前**：`hlt` 要等到下一次中断才醒，而下半部队列里
        // 可能已经排了活（比如刚才那次 tick 投进来的重传）。
        //
        // **有界**：`drain_bottom` 一次最多处理 `MAX_BOTTOM`(32) 条，不无限循环。
        if drain_bottom() > 0 {
            BOTTOM_HANDLED.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        if cpu < crate::arch::x86_64::cpu::MAX_CPUS {
            IDLE_HLT[cpu].fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: hlt 只停到下一个中断；上面已开窗口（IF=1），所以本地 tick 或
        // resched IPI 都能叫醒它。不访问内存、不动栈。
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
}

// ---- P6：每 CPU 定时器轮（ADR-058）----
//
// 为什么放 `sched` 而不是 `time`：轮到点要叫醒任务，放 `time` 就新增 `time -> sched` 边，
// 而 `time` 在环 A 内、`sched` 是环外单点 ⇒ 会把 sched 拉进强连通分量，SCC 闸与棘轮同时红。
// 放这里则只用到已有的 `sched -> sync`（锁）与 `sched -> time`（TSC）边，依赖图不变。

/// 定时器轮的保留队列号：不与任何 `WaitQueue`（0..MAX_WAIT_QUEUES）冲突，
/// 所以它的世代号不会被误当成某个等待队列的唤醒。
const TIMER_QID: u8 = u8::MAX;
/// 每 CPU 的到期项槽数。**上限**，不是 workload 钉出来的（与 ADR-054 的 16×16 同一口径）。
const WHEEL_SLOTS: usize = 64;

#[derive(Clone, Copy)]
struct TimerEntry {
    used: bool,
    deadline: u64,
    task: usize,
    token: crate::sync::WaitToken,
}

struct Wheel {
    slots: [TimerEntry; WHEEL_SLOTS],
    seq: u64,
    registered: u64,
    fired: u64,
}

/// 每 CPU 一个轮，锁与数据同体（`RANK_TIMER`）。`Wheel` 全是普通数据 ⇒ Send ⇒ 锁自动 Sync，
/// 不需要再包一层 UnsafeCell（比 `RoleCell`/`OpsCell` 少三处 unsafe）。
static WHEELS: [crate::sync::IrqSpinLock<Wheel>; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { crate::sync::IrqSpinLock::new_isr_taken(crate::sync::RANK_TIMER, Wheel {
        slots: [TimerEntry { used: false, deadline: 0, task: 0,
                 token: crate::sync::WaitToken { queue: TIMER_QID, seq: 0 } }; WHEEL_SLOTS],
        seq: 0, registered: 0, fired: 0,
    }) }; crate::arch::x86_64::cpu::MAX_CPUS];

/// 睡到 `deadline`（TSC 绝对值）。返回 true = 由定时器叫醒（到期），
/// false = 没睡成（槽满/不是任务/已过期）或被别人提前叫醒。
/// **必须放锁后再切走**（ADR-053 决策 2）：持轮锁睡眠会让锁在整段睡眠里不释放。
pub fn sleep_until(deadline: u64) -> bool {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS {
        return false;
    }
    if deadline <= crate::tsc::now() {
        return false; // 已过期：不睡，调用方自己决定怎么处理
    }
    let me = current_id();
    let token = {
        let mut g = WHEELS[cpu].lock();
        let w = g.get();
        let Some(slot) = w.slots.iter().position(|e| !e.used) else {
            return false; // 槽满：不阻塞，调用方必须处理
        };
        w.seq = w.seq.wrapping_add(1);
        let tok = crate::sync::WaitToken { queue: TIMER_QID, seq: w.seq };
        w.slots[slot] = TimerEntry { used: true, deadline, task: me, token: tok };
        w.registered += 1;
        tok
    };
    if !block_current(token) {
        let mut g = WHEELS[cpu].lock();
        let w = g.get();
        for e in w.slots.iter_mut() {
            if e.used && e.token == token {
                e.used = false;
            }
        }
        return false;
    }
    yield_now(); // 锁已放掉，这时才切走
    // 回来：条目已被 wheel_tick 摘掉 ⇒ 是到期叫醒；还在 ⇒ 被别人提前叫醒，自己摘掉
    let mut g = WHEELS[cpu].lock();
    let w = g.get();
    for e in w.slots.iter_mut() {
        if e.used && e.task == me && e.token == token {
            e.used = false;
            return false;
        }
    }
    true
}

/// tick 路径上扫轮：把到期的项叫醒。**在 ISR 顶半之外**调用（`preempt_point` 开头），
/// 所以可以取锁；顶半只立牌，不碰轮（ADR-047 决策 7）。
fn wheel_tick(cpu: usize) {
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS {
        return;
    }
    let now = crate::tsc::now();
    let mut g = WHEELS[cpu].lock();
    let w = g.get();
    for e in w.slots.iter_mut() {
        if e.used && e.deadline <= now {
            e.used = false;
            w.fired += 1;
            // 持 TIMER(6) 取 RUNQ(8)：方向合法，见 lock-order.md
            let _ = wake_task(e.task, e.token);
        }
    }
}

/// `(registered, fired, 仍挂着的项数)`。判据用它对账，不靠串口猜。
pub fn timer_stats(cpu: usize) -> (u64, u64, usize) {
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS {
        return (0, 0, 0);
    }
    let mut g = WHEELS[cpu].lock();
    let w = g.get();
    (w.registered, w.fired, w.slots.iter().filter(|e| e.used).count())
}

/// 每个 CPU 的 idle 任务进入 `hlt` 的次数（P5 的见证读数）。
static IDLE_HLT: [core::sync::atomic::AtomicU64; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { core::sync::atomic::AtomicU64::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];

/// idle 的 hlt 次数。**这是内核自报**，宿主机只能解析这一行，不是独立见证（ADR-057 写明）。
pub fn idle_hlt_count(cpu: usize) -> u64 {
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS { return 0; }
    IDLE_HLT[cpu].load(Ordering::Relaxed)
}

/// 给**本 CPU**登记一个专属 idle 任务（ADR-051 决策 3，P3b-2）。
/// 幂等：已登记就直接返回 true。栈是静态的，`owned` 为空，所以 `reap` 永远不会碰它。
pub fn init_idle() -> bool {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    if cpu >= crate::arch::x86_64::cpu::MAX_CPUS {
        return false;
    }
    if idle_of(cpu) != usize::MAX {
        return true;
    }
    let base = IDLE_STACKS[cpu].0.get() as u64;
    let (lo, hi) = (base, base + IDLE_STACK_BYTES as u64);
    let mut s = rq(cpu);
    // 不用 slot 0：那是启动/空闲上下文的位置，`init_boot_task`/`init_idle_task` 会重写它。
    // **ADR-244：同一条判据**（Free 且袋已空）。空闲上下文的 `Task` 字面量同样整体覆盖槽位。
    let Some(slot) = (1..MAX_TASKS)
        .find(|&i| s.tasks[i].state == TaskState::Free && s.tasks[i].owned.count() == 0)
    else {
        return false;
    };
    wake_clear(&mut s, slot);
    let f = (hi - trap::TRAP_FRAME_BYTES as u64) as usize;
    let mut frame = [0u64; 23];
    frame[16] = 0;
    frame[17] = 0;
    frame[RIP_WORD] = idle_entry as *const () as u64;
    frame[19] = trap::kcode_sel();
    frame[20] = 0x2; // IF 由 CPU 供（ADR-021），与 spawn 同一条规矩
    frame[21] = hi - 16;
    frame[22] = trap::kdata_sel();
    for (i, v) in frame.iter().enumerate() {
        // SAFETY: f..f+23*8 落在 IDLE_STACKS[cpu] 这个静态数组内（hi 是它的上界），
        // 16 字节对齐满足 u64 写入；此刻本 CPU 持队列锁且 IF=0，没有并发读者。
        unsafe { core::ptr::write_volatile((f + i * 8) as *mut u64, *v) };
    }
    let gi = gidx(cpu, slot);
    s.tasks[slot] = Task {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        frame: f as u64,
        kstack_lo: lo,
        kstack_hi: hi,
        kstack_top: hi - 16,
        stack_lo: lo,
        stack_hi: hi,
        guarded: false, // .bss 数组，与启动栈同理：上一格属于同一个静态量
        filled: false, // 同上：这条栈也没有哨兵基线
        state: TaskState::Runnable,
        user: false,
        xsave_pa: 0,
        xsave_pages: 0,
        resident: true, // 兜底 idle 永不退出（ADR-051）：它是"没人可换"时的最后一格
        never_ran: true, // §481：首次运行必须开窗（合成帧 rflags=0x2）
        held: false,
        proc_id: crate::proc::NO_PROC,
        as_slot: NO_ASPACE,
        #[cfg(feature = "handles")]
        cred: None,
        as_pml4: 0,
        on_cpu: cpu as u8,
        runs: 0,
        left_tsc: 0,
        switch_tsc: 0,
        busy_tsc: 0,
        owned: OwnedSet::new(),
    };
    IDLE_GIDX[cpu].store(gi, Ordering::Release);
    true
}

/// 建一个任务：保留 `STACK_VA_PAGES` 页，最低那一页永不映射当 guard。
/// 新任务挂在**调用者所在 CPU** 的队列上（`Task::on_cpu`），返回值是全局任务下标。
/// 建一个任务。**默认不是常驻工人**：收尾判据会在用例跑完之后把它点名。
/// 只有"设计上不退出"的启动路径工人要走 `spawn_resident`（名单见 `Task::resident`）。
pub fn spawn(entry: fn() -> !) -> Result<usize, mm::MmError> {
    spawn_inner(entry, false)
}

/// 与 `spawn` 同一件事，但把这个任务登记进**常驻名单**（ADR-050 未决 1 的另一半）。
/// 今天唯一的调用点是 AP 的工人循环（`smp.rs`）：它按设计不退出，`stop_aps()` 之后
/// 才随那条 CPU 一起停机。装进 hooks 表而不是让 arch 直调 sched，与 `spawn` 同一条理由。
pub fn spawn_resident(entry: fn() -> !) -> Result<usize, mm::MmError> {
    spawn_inner(entry, true)
}

/// spawn 内部步骤追踪开关（BACKLOG §470）。
///
/// **为什么需要它**：`a2-exec-bad` 连跑 4 次有 2 次 HANG，卡点不固定
/// （一次在 `spawn#3 前`、一次在 `spawn#4 后`）⇒ 不是确定性死锁。
/// 而 `spawn_inner` 有四个可能阻塞的点（VMM / PMM / VMM+PMM / RUNQ），
/// 不打标记就分不清卡在哪一把锁上。
///
/// **只在使用例显式打开时打**：它是公共函数，默认静默（否则每条 spawn
/// 都多 4 行串口，而串口吞吐本身是要盯的量）。
pub static SPAWN_TRACE: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);



fn spawn_inner(entry: fn() -> !, resident: bool) -> Result<usize, mm::MmError> {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    // 分配走 mm 的锁，**不能**在已经拿着自己队列的时候做：
    // 队列的 SAFETY 前提是"只由本 CPU 碰"，而 mm 的等待时间完全可能跨过别的 CPU 的观察点。
    strace("spawn: S1 前 alloc_va_range");
    let win = mm::alloc_va_range(STACK_VA_PAGES).ok_or(mm::MmError::OutOfMemory)?;
    strace("spawn: S1 后");
    let map_lo = win.0 + mm::PAGE as u64; // 第一页留 guard
    strace("spawn: S2 前 phys_alloc");
    let frames = mm::phys_alloc(STACK_PAGES.trailing_zeros() as u8, MOD_STACK_TASK)?;
    strace("spawn: S2 后");
    strace("spawn: S3 前 map");
    let m = mm::map(VirtAddr(map_lo), frames, PageFlags::RW)?;
    strace("spawn: S3 后");
    // 这一句以前是 `core::mem::forget(m)`，注释写"任务栈与内核同寿命：M3a 不做回收"。
    // M4-2 把它作废了：**任务会结束，所以它的栈必须有一个能在结束时还回去的主人**。
    // 忘记句柄的代价已经在台账上出现过两次（Done 的任务永久占格；页框与 VA 保留有去无回）。
    let mut owned = OwnedSet::new();
    owned.push(m)?;
    let stack_hi = win.0 + (STACK_VA_PAGES as u64) * mm::PAGE as u64;
    // 量测：先把整段栈填成哨兵（ADR-760 §7 第 −1 条）。**必须在写首次运行的异常帧之前**，
    // 否则那一帧会被当成「用过」的足迹，每条栈都凭空多报 184 字节。
    // SAFETY: [map_lo, stack_hi) 是刚 map 出来、由 `owned` 独占的这段栈，尚无第二个引用。
    stack_fill(map_lo, stack_hi);

    strace("spawn: S4 前 rq");
    let mut s = rq(cpu);
    strace("spawn: S4 后");
    // **ADR-244：选槽要求「Free **且** 袋已空」。**
    //
    // 原来只看 `state == Free`，而 `terminate_task` 是在**持 RUNQ 时**就标 Free 的
    // （`release_owned` 要等放锁之后，见 ADR-047 决策 2）。于是存在一个窗口：
    // **槽是 Free、袋里还挂着映射**。这时覆盖 `s.tasks[slot] = Task {...}` 会把旧袋
    // 连同里面的 `OwnedItem` 一起遗弃 —— `OwnedSet` 没有 `Drop`，所以
    // `Mapping::drop` 根本不跑：**内核栈 4 页 + 1 条 VA 保留永久漏掉**。
    //
    // 实测（`t_q2_workload_slots`，3 跑取中位）：
    //   spawn后 f97392 va28 → spawn 的 7 条全部结束后 f97420 va21（正确，+28/-7）
    //   同一份代码另两跑：                          → f97417 va22（只 +24/-6，差一条栈）
    // 而且**再等 3e9 cycles 也不变**（`q2-再等` 那行前后读数完全相同）⇒ 不是"回来得晚"，
    // 是永久漏。逐条诊断 7 条线程全是 `Free owned=0 kstack_lo=0`，正是因为**漏的那条
    // 槽已被这个新任务复用并覆盖**，新任务自己正常走完了生命周期。
    //
    // 不这里就地释放旧袋：那要在持 RUNQ 时 drop `Mapping`（取 VMM、等 shootdown），
    // 正是 ADR-047 决策 2 禁止的反向嵌套。**跳过**让 `reap` 在抢占点收它才是对的路径。
    let mut skipped = 0u64;
    let slot = (0..MAX_TASKS)
        .find(|&i| {
            let st = &s.tasks[i];
            if st.state != TaskState::Free {
                return false;
            }
            // 袋不空 ⇒ 还没被回收，不能用（用了就是覆盖 = 漏掉它的映射）
            if st.owned.count() > 0 {
                skipped += 1;
                return false;
            }
            true
        })
        .ok_or(mm::MmError::Unsupported)?;
    if skipped > 0 {
        SPAWN_SKIPPED_STALE.fetch_add(skipped, Ordering::Relaxed);
    }
    // 合成首次运行的异常帧：放在栈顶往下，字段顺序必须与 trap::TrapFrame 逐格一致。
    let f = (stack_hi - trap::TRAP_FRAME_BYTES as u64) as usize;
    let mut frame = [0u64; 23];
    // cr2..rax 全 0；vector/error_code 用 0（context_load 会跳过它们）
    frame[16] = 0; // vector
    frame[17] = 0; // error_code
    frame[RIP_WORD] = trampoline as *const () as u64; // rip
    frame[19] = trap::kcode_sel(); // cs
    // rflags 写成 **IF=0**（只剩保留位 0x2）。这不是"忘了开中断"：
    // ADR-021 规定 IF 属于 CPU，`context_load` 在换入的那一刻按本 CPU 的窗口状态改写这一位。
    // M3a 的旧写法是在这里手工置 IF（0x202），因为那时任务自带 rflags 是硬件默认行为，
    // 写 0x2 会让首次运行的任务永久聋掉、整个用例挂死。现在这条依赖已经从"约定"
    // 变成"由 CPU 供 IF"的机制，挂死的那条路不存在了——`t_if_belongs_to_cpu` 数的就是这件事。
    frame[20] = 0x2;
    frame[21] = stack_hi - 16; // 任务自己的 rsp
    frame[22] = trap::kdata_sel(); // ss
    for (i, v) in frame.iter().enumerate() {
        // SAFETY: f 落在刚映射的栈内，长度 23*8 字节已按上面算过不越界
        unsafe { core::ptr::write_volatile((f + i * 8) as *mut u64, *v) };
    }
    s.entries[slot] = Some(entry);
    wake_clear(&mut s, slot);
    s.tasks[slot] = Task {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        frame: f as u64,
        kstack_lo: map_lo,
        kstack_hi: stack_hi,
        kstack_top: stack_hi - 16,
        stack_lo: map_lo,
        stack_hi,
        guarded: true,
        filled: true, // 上面 `stack_fill(map_lo, stack_hi)` 刚填过
        state: TaskState::Runnable,
        user: false,
        xsave_pa: 0,
        xsave_pages: 0,
        resident,
        // §481：**首次运行必须开窗**。合成帧 `rflags=0x2`（IF=0），而首次运行没有
        // 「中断帧把 IF 装回来」那一步 ⇒ 自旋等门的任务（`q2_worker`）会带 IF=0 自旋，
        // tick 进不来 ⇒ `need` 不置位 ⇒ 永不换人 ⇒ 整机停摆（实测 120s HANG）。
        never_ran: true,
        held: false,
        proc_id: crate::proc::NO_PROC,
        as_slot: NO_ASPACE,
        #[cfg(feature = "handles")]
        cred: None,
        as_pml4: 0,
        on_cpu: cpu as u8,
        runs: 0,
        left_tsc: 0,
        switch_tsc: 0,
        busy_tsc: 0,
        owned,
    };
    // ADR-869：与 spawn_user_inner 同一条复用纪律。
    signal::clear_task(gidx(cpu, slot));
    Ok(gidx(cpu, slot))
}

/// 建一个**用户态**任务：一条自己的内核栈 + ring3 的入口与用户栈。
/// `res` 是它名下的其余资源（容器装进来的代码/数据/用户栈，见 `user::load`）；
/// 本函数只再加一条**内核栈**：ring3 陷入时硬件按 `TSS.rsp0` 切到那里，异常帧落在里面，
/// 所以它与任务同生同死——既不算 CPU 的，也不算镜像的。
/// 三条规则：①帧必须落在内核栈上，那道"帧在不在这条栈上"的检查才继续成立；
/// ②首次运行的帧同样是 `TrapFrame`（`cs/ss` 是 RPL3、`rsp` 指向用户栈），
/// 与内核任务共用 `context_load`；③`rflags` 里不写 IF——IF 由 CPU 供（ADR-021）。
/// 建一条用户线程。`arg` 写进首帧的 `rdi`（`TrapFrame` 的第 10 格），
/// 也就是子线程第一条用户指令看到的第一个参数（ADR-075 决策 5）。
/// **既有调用点全部传 0** ⇒ 行为逐字不变（`t_elf_load_run` 那一族本来就不看 rdi）。
pub fn spawn_user(entry_rip: u64, user_stack_top: u64, arg: u64, res: OwnedSet) -> Result<usize, mm::MmError> {
    spawn_user_inner(entry_rip, user_stack_top, arg, res, false, false)
}

/// 同 [`spawn_user`]，但**发布时即处于「保持」态**（ADR-754）。
///
/// 保持位在**建槽的同一次持锁里**置上，所以不存在「先 Runnable 发布、再补一个
/// `hold_task`」的抢跑窗口：SMP 上那个窗口里任务可能已经跑完、退出、被另一核的
/// `reap` 收掉——那就把保持做成了赛跑。
///
/// 谁来放：用例读完 `.slots` 之后 `terminate_task`（它清保持位并按既有路径回收），
/// 或者显式 `release_task` 再交给 `reap`。用户程序**完全不知道**这件事存在。
pub fn spawn_user_held(entry_rip: u64, user_stack_top: u64, arg: u64, res: OwnedSet) -> Result<usize, mm::MmError> {
    #[cfg(feature = "fault-handshake-no-hold")]
    {
        // 负样本（ADR-754 §5）：**保持位灌成空转**，其余一字不改。
        return spawn_user_inner(entry_rip, user_stack_top, arg, res, false, false);
    }
    #[cfg(not(feature = "fault-handshake-no-hold"))]
    {
        spawn_user_inner(entry_rip, user_stack_top, arg, res, false, true)
    }
}

/// 同 [`spawn_user`]，但发布时即处于 start-token 停住态（ADR-275）。
/// `thread_create` 先补完 AS/Proc 所有权再由 16/84 号显式放行；Runnable 发布会留下 SMP 抢跑窗口。
pub fn spawn_user_parked(entry_rip: u64, user_stack_top: u64, arg: u64, res: OwnedSet) -> Result<usize, mm::MmError> {
    spawn_user_inner(entry_rip, user_stack_top, arg, res, true, false)
}

fn spawn_user_inner(entry_rip: u64, user_stack_top: u64, arg: u64, mut res: OwnedSet, parked: bool, held: bool) -> Result<usize, mm::MmError> {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    let win = mm::alloc_va_range(USER_STACK_VA_PAGES).ok_or(mm::MmError::OutOfMemory)?;
    let map_lo = win.0 + mm::PAGE as u64;
    let frames = mm::phys_alloc(USER_KSTACK_PAGES.trailing_zeros() as u8, MOD_STACK_KUSER)?;
    let m = mm::map(VirtAddr(map_lo), frames, PageFlags::RW)?;
    res.push(m)?;
    let kstack_hi = win.0 + (USER_STACK_VA_PAGES as u64) * mm::PAGE as u64;
    // 量测：与 `spawn_inner` 同一处、同一理由 —— 用户任务的内核栈也要先填哨兵，
    // 否则 ring3 那条链的水位永远读不到（第二条件下 `used` 会被旧内容顶成 cap）。
    stack_fill(map_lo, kstack_hi);

    let mut s = rq(cpu);
    // **ADR-244：与 `spawn_inner` 同一条判据**（Free **且** 袋已空）。
    // 用户任务也一样：覆盖一个「Free 但袋还满」的槽，会遗弃它名下的容器段映射与整条内核栈。
    let slot = (0..MAX_TASKS)
        .find(|&i| s.tasks[i].state == TaskState::Free && s.tasks[i].owned.count() == 0)
        .ok_or(mm::MmError::Unsupported)?;
    let f = (kstack_hi - trap::TRAP_FRAME_BYTES as u64) as usize;
    let mut frame = [0u64; 23];
    frame[16] = 0; // vector
    frame[17] = 0; // error_code
    frame[RDI_WORD] = arg; // 用户入口的第一个参数（16 号传的是 StartupInfo 的 VA）
    frame[RIP_WORD] = entry_rip; // 用户代码入口
    frame[19] = trap::ucode_sel(); // cs = 0x23（RPL3）
    // 与内核任务同理：IF 由 CPU 供（ADR-021），这里只留保留位 0x2。
    // 差别在于这个值会随 iretq 装进 ring3 的 rflags——用户态能收中断，是因为
    // 换入它的那一刻本 CPU 的窗口是开的，不是因为这里写了 0x202。
    frame[20] = 0x2;
    frame[21] = user_stack_top; // 用户 rsp
    frame[22] = trap::udata_sel(); // ss = 0x1b（RPL3）
    for (i, v) in frame.iter().enumerate() {
        // SAFETY: f 落在刚映射的内核栈内，长度 23*8 字节已按上面算过不越界
        unsafe { core::ptr::write_volatile((f + i * 8) as *mut u64, *v) };
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let gidx = gidx(cpu, slot);
    // queue 15 是 start-token 的合成队列号（见 sched/user.rs 的 start_token）：
    // 不注册任何等待队列项，只借用 `Blocked` 状态机让 picker/terminate/收尾都按既有判据走。
    let state = if parked {
        TaskState::Blocked(crate::sync::WaitToken {
            queue: 15,
            seq: ((gidx as u64) << 32) | u64::from(id),
        })
    } else {
        TaskState::Runnable
    };
    // **ADR-346 WP-1a**：给这个用户任务分配 XSAVE 区。
    //
    // 约束 4：**分配失败必须拒绝该任务创建**，不得静默降级成
    // 「这个任务没有 FPU 状态」（那会让它在用 SSE 时静默错数）。
    // 所以这里返回 `OutOfMemory` 而不是继续。
    let (xsave_pa, xsave_pages) = if crate::arch::x86_64::fpu::available() {
        match crate::arch::x86_64::fpu::alloc_area() {
            Ok(a) => (a.pa, a.pages as u16),
            Err(_) => return Err(mm::MmError::OutOfMemory),
        }
    } else {
        (0, 0)
    };
    s.entries[slot] = None; // 用户任务没有内核入口函数
    wake_clear(&mut s, slot);
    s.tasks[slot] = Task {
        id,
        frame: f as u64,
        kstack_lo: map_lo,
        kstack_hi,
        kstack_top: kstack_hi - 16,
        stack_lo: 0,
        stack_hi: 0,
        guarded: true,
        filled: true, // 上面 `stack_fill(map_lo, kstack_hi)` 刚填过
        state,
        user: true,
        xsave_pa,
        xsave_pages,
        resident: false, // 用户任务永远不进常驻名单：收尾判据对它本来就点名（ADR-050）
        never_ran: false, // 用户任务走 `user` 那条分支强制开窗，不靠这个标记
        held,
        proc_id: crate::proc::NO_PROC,
        as_slot: NO_ASPACE,
        #[cfg(feature = "handles")]
        cred: None,
        as_pml4: 0,
        on_cpu: cpu as u8,
        runs: 0,
        left_tsc: 0,
        switch_tsc: 0,
        busy_tsc: 0,
        owned: res,
    };
    // ADR-869：槽号复用，新任务必须从零信号状态开始（防继承死者的 handler/mask/pending）。
    signal::clear_task(gidx);
    Ok(gidx)
}

/// 所有任务入口的统一跳板。
extern "C" fn trampoline() -> ! {
    let me = current_id();
    // 入口指针要在**放掉队列锁之后**再调：工人函数体里会 spawn、会结束任务，那都要取队列锁，
    // 拿着锁调它 = 同 CPU 重入 = 当场 L4（ADR-047 决策 2：持锁不许跨未知回调）。
    let entry = {
        let s = my_rq();
        s.entries[slot_of(me)]
    };
    if let Some(f) = entry {
        f();
    }
    // W3 P3：工人函数返回 = 正常退出（exit_code=0）。顺序是"先置结局、再摘牌"：
    // 等待方以 Done 当"结局可读"的凭据，反序给它一个看到 Done 却读不到退出码的空窗。
    // proc_id 是一次性边令牌（取走即置回 NO_PROC），所以自己调过 finish_current、
    // 又从工人函数 return 出来的任务不会被减两次线程计数。
    let pid = my_rq().tasks[slot_of(me)].proc_id;
    let child_parent = if pid != crate::proc::NO_PROC {
        my_rq().tasks[slot_of(me)].proc_id = crate::proc::NO_PROC;
        crate::proc::proc_thread_exited(pid, 0)
    } else {
        None
    };
    {
        let mut s = my_rq();
        s.tasks[slot_of(me)].state = TaskState::Done;
    }
    notify_child_exit(child_parent);
    loop {
        crate::tsc::spin(1000);
    }
}

static RUN: AtomicBool = AtomicBool::new(true);

/// 工作任务的主循环靠它判断"该收工了"。收工 = 把自己标成 Done，
/// 然后等下一次 tick 把自己换下去（本里程碑**没有**主动让出，见模块头第 1 条：
/// 只有异常帧这一种续跑格式，所以"任务自己放弃 CPU"也必须由时钟来推进）。
pub fn should_run() -> bool {
    RUN.load(Ordering::Relaxed)
}

pub fn stop_workers() {
    RUN.store(false, Ordering::Relaxed);
}

/// 打开工作循环的闸门。每个要用工人的用例**自己**调一次：
/// `RUN` 是全局的收工标志，而 `.ktests` 的枚举顺序由链接顺序决定，
/// 不能假设"上一个用例没把它关掉"——那样同一个构建会因为顺序不同给出两种样本数。
pub fn start_workers() {
    RUN.store(true, Ordering::Relaxed);
}

/// 等到任务 0（开窗口的那个上下文）重新拿到 CPU。
///
/// 关闭中断的动必须由**开启它的**上下文执行，否则别的任务会带着 IF=1 一直占着 CPU，
/// 而窗口的另一半代码永远不会跑（实测就是这么挂死的）。本函数在窗口内调用。
pub fn wait_for_boot_task(budget_cycles: u64) -> bool {
    let t0 = crate::tsc::now();
    while current_id() != 0 {
        if crate::tsc::now() - t0 > budget_cycles {
            return false;
        }
        crate::tsc::spin(20_000);
    }
    true
}

// ---- P6a（ADR-071 决策 1）：任务/进程收工的等待与唤醒 ----
//
// 形状照定时器轮那一套（保留队列号 + 自己的表 + block_current），**不占 `WaitQueue` 的 16×16 槽**：
// 那些槽是给"用户任务条件变量"用的，把内核等待塞进去会让"队列满"这种业务错误码去承载内核契约违例。
//
// **收工出口只发布、不在那里唤醒**：`kill_current` 可能在持着 VMM(20) 的故障路径上被调到，
// 而 `wake_task` 要取目标 CPU 的 RUNQ(8) ⇒ 20→8 的反向嵌套（per-CPU 等级栈看得见，当场 L4）。
// 所以出口只做原子写（置 signal + 把等待槽标成"已置信号"），真唤醒放在 `preempt_point` 里
// **need 闸之后**那一处——与 `wheel_tick` 同一个位置、同一条安全论证：need 只由 tick/resched IPI 立，
// 而那些只在 IF=1 时被取走 ⇒ 被中断的上下文不可能持着锁。代价是唤醒最多晚一个 tick，如实记。

/// 任务/进程等待的保留队列号（与 `TIMER_QID = u8::MAX` 同一手法：只出现在 token 里）。
const TASK_QID: u8 = u8::MAX - 1;
/// 等待者槽数。**上限**，不是 workload 钉出来的（与 `WHEEL_SLOTS` 同一口径）：
/// 今天 `MAX_PROCESSES = 4`、用例里同时等待的不超过 2 个，取 8 留一倍余量。
const TASK_WAIT_SLOTS: usize = 8;
/// 等的是任务槽还是进程。
const TW_TASK: u8 = 1;
const TW_PROC: u8 = 2;
/// 槽状态：0 空 → 1 已占未武装 → 2 已武装 → 3 已置信号待唤醒 → 4 已唤醒（等调用方读走 observed）。
/// **先写字段、最后用 Release 写 state=2**；唤醒方用 Acquire 读 state ⇒ 看到 2 就一定看得到字段。
/// 这条顺序是"不丢唤醒"的全部要点：武装在前、查条件在后，
/// 若信号在武装之前就置好了，调用方那次查条件会看见并直接返回。
const TW_FREE: u8 = 0;
const TW_CLAIMED: u8 = 1;
const TW_ARMED: u8 = 2;
const TW_SIGNALLED: u8 = 3;
const TW_WOKEN: u8 = 4;

struct TaskWaiter {
    state: core::sync::atomic::AtomicU8,
    kind: core::sync::atomic::AtomicU8,
    target: core::sync::atomic::AtomicU32,
    waiter: core::sync::atomic::AtomicU32,
    seq: core::sync::atomic::AtomicU64,
    deadline: core::sync::atomic::AtomicU64,
    observed: core::sync::atomic::AtomicU32,
}

static TASK_WAITERS: [TaskWaiter; TASK_WAIT_SLOTS] = [const {
    TaskWaiter {
        state: core::sync::atomic::AtomicU8::new(TW_FREE),
        kind: core::sync::atomic::AtomicU8::new(0),
        target: core::sync::atomic::AtomicU32::new(0),
        waiter: core::sync::atomic::AtomicU32::new(0),
        seq: core::sync::atomic::AtomicU64::new(0),
        deadline: core::sync::atomic::AtomicU64::new(0),
        observed: core::sync::atomic::AtomicU32::new(0),
    }
}; TASK_WAIT_SLOTS];

static TASK_WAKE_PENDING: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// 当前**已武装**的等待者数（P6c）。有了它，`task_wake_tick` 在"没人等待"时只做一次 Acquire 读，
/// 不再每圈扫 8 个槽——那是 P6a 记在 `p4-tolerance.md` 上的成本账（抢占点与 idle 每圈都扫）。
/// 只数 ARMED 状态的进出：登记时 +1，被信号/超时唤醒时 -1；调用方自己读走结果那一支不减
/// （它离开 ARMED 是在登记之后立刻查条件成立那条路，那里也要减，见 task_wait_take）。
static TASK_ARMED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static TASK_WAIT_SEQ: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);
/// 观测计数：登记过几次、被信号唤醒几次、超时几次、槽满拒过几次。
/// 没有这四个数，"等待真的阻塞过"只能指着一句"返回了 true"空谈。
static TW_REGISTERED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TW_SIGNALED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TW_TIMEOUTS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TW_FULL: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// §195 的三个**违例可见性**计数（不是业务量）：
/// `TW_WAKE_MISS` = drain 消费了槽但 `wake_task` 失败（等待者那时还没 Blocked）。
/// 旧代码把这个 false 用 `let _ =` 吞掉，于是唤醒被提前投递然后丢弃 ⇒ 永久停住（§194 测到的 B1）。
/// `TW_ARMED_FLOOR`/`TW_PENDING_FLOOR` = 饱和减撞到 0 的次数。**正常跑必须恒为 0**；
/// 非 0 就说明"谁转出 {ARMED,SIGNALLED} 谁减一次"这条不变量被破了，比下溢成 u64::MAX 好查得多。
static TW_WAKE_MISS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TW_ARMED_FLOOR: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TW_PENDING_FLOOR: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 饱和减：到 0 就不减并记一次违例。`fetch_sub` 在 usize 上双减会回绕成 u64::MAX（§194 实测），
/// 那会让判别表把"计数坏了"读成"有等待者"。这里让下溢**不可能**，同时把违例留成可读的数。
fn sat_dec(c: &core::sync::atomic::AtomicUsize, floor: &core::sync::atomic::AtomicU64) {
    use core::sync::atomic::Ordering as O;
    if c.try_update(O::AcqRel, O::Relaxed, |v| if v == 0 { None } else { Some(v - 1) }).is_err() {
        floor.fetch_add(1, O::Relaxed);
    }
}

/// 槽状态快照（§195 的 post-block 再查要用）。
fn task_wait_state(slot: usize) -> u8 {
    TASK_WAITERS[slot].state.load(Ordering::Acquire)
}

/// §195：`block_current` 之后**再查一次槽**。返回 true = 槽已被 drain 消费成 WOKEN。
/// 为什么必须再查：登记与 block_current 之间等待者还是 Running，drain 若在这段窗口里消费了槽，
/// `wake_task` 会失败（目标不是 Blocked），槽却已经 WOKEN、ARMED/PENDING 已减 ⇒
/// 之后 block_current 把等待者永久停住。这一支负责**自己把牌翻回来**（ADR-073 补记）。
fn wait_slot_already_drained(slot: usize, me: usize, token: crate::sync::WaitToken) -> bool {
    if task_wait_state(slot) != TW_WOKEN {
        return false;
    }
    // 把 block_current 置的 Blocked(token) 翻回 Runnable；若 drain 那次 wake 已成功，
    // 这里看到的是 Runnable ⇒ 返回 false，是无效操作，不改语义（ADR-053 决策 4）。
    let _ = wake_task(me, token);
    true
}

/// 三个违例计数给用例与宿主机仪器用（与 `task_wait_stats` 同一姿态，不动它的四元组签名）。
pub fn task_wait_health() -> (u64, u64, u64) {
    (
        TW_WAKE_MISS.load(Ordering::Relaxed),
        TW_ARMED_FLOOR.load(Ordering::Relaxed),
        TW_PENDING_FLOOR.load(Ordering::Relaxed),
    )
}

/// 这四个数给用例与 `object_wait` 的判据用（与 `sync::stats()` 同一姿态）。
pub fn task_wait_stats() -> (u64, u64, u64, u64) {
    (
        TW_REGISTERED.load(Ordering::Relaxed),
        TW_SIGNALED.load(Ordering::Relaxed),
        TW_TIMEOUTS.load(Ordering::Relaxed),
        TW_FULL.load(Ordering::Relaxed),
    )
}

/// 收工出口调它：**只原子写，不取任何锁、不唤醒**（理由见上面那段）。
/// `observed` 对任务等待是 1，对进程等待是进程的 signal（`TERMINATED | 退出码`）。
pub fn task_wait_signal(kind: u8, target: u32, observed: u32) {
    use core::sync::atomic::Ordering as O;
    for w in TASK_WAITERS.iter() {
        if w.state.load(O::Acquire) == TW_ARMED
            && w.kind.load(O::Relaxed) == kind
            && w.target.load(O::Relaxed) == target
        {
            w.observed.store(observed, O::Relaxed);
            w.state.store(TW_SIGNALLED, O::Release);
            TASK_WAKE_PENDING.fetch_add(1, O::AcqRel);
            TW_SIGNALED.fetch_add(1, O::Relaxed);
        }
    }
}

/// 在 `preempt_point` 的 need 闸之后调：把"已置信号"与"已到期"的等待者真唤醒。
/// 这里可以取 RUNQ（`wake_task` 内部取），因为被中断的上下文不可能持锁（同 `wheel_tick` 的论证）。
/// 返回 `(还有 armed 等待者, 本轮真的叫醒了某个任务)`。
/// 第二格给 idle 用：被唤醒的任务已经是 Runnable，停表时没有 tick 来抢占 idle，
/// idle 必须自己 `yield_now()` 让出去，不能只靠 `continue` 空转（grind #6 的 t_syncprobe
/// HANG 即 timeout 到期把父任务标 Runnable 后，idle 无人可抢占的形态）。
fn task_wake_tick() -> (bool, bool) {
    use core::sync::atomic::Ordering as O;
    // 没人武装也没有待唤醒 ⇒ 一次读就返回（这是 idle 与每个抢占点都要走的热路径）
    if TASK_ARMED.load(O::Acquire) == 0 && TASK_WAKE_PENDING.load(O::Acquire) == 0 {
        return (false, false);
    }
    if TASK_WAKE_PENDING.load(O::Acquire) == 0 {
        // 没有信号也要看超时：超时是时间到了，不是谁发布的
        let now = crate::tsc::now();
        let mut any = false;
        for w in TASK_WAITERS.iter() {
            if w.state.load(O::Acquire) == TW_ARMED && w.deadline.load(O::Relaxed) <= now {
                any = true;
                break;
            }
        }
        if !any {
            return (false, false);
        }
    }
    let now = crate::tsc::now();
    let mut woke = false;
    for w in TASK_WAITERS.iter() {
        let st = w.state.load(O::Acquire);
        let expired = st == TW_ARMED && w.deadline.load(O::Relaxed) <= now;
        if st != TW_SIGNALLED && !expired {
            continue;
        }
        // §195：**CAS 消费**。旧写法是 load-then-store，两个 drain 并发会各自减一次计数
        // （BSP 的 tick 抢占点与 idle 都调这里）⇒ ARMED 下溢成 u64::MAX（§194 run-099 实测）。
        // 只有把 st 改成 WOKEN 的那一个才减；CAS 失败说明别人（另一个 drain 或 take）已转出。
        if w.state.compare_exchange(st, TW_WOKEN, O::AcqRel, O::Relaxed).is_err() {
            continue;
        }
        if expired {
            // 超时那条路 observed 必须是 0。写在 CAS 之后：只有真消费了才动这个槽的字段，
            // 免得把 0 写进一个已被 take 释放、甚至已被别人重新登记的槽。
            w.observed.store(0, O::Relaxed);
            // 修复㉙（§三十九）：**TW_PROC 的超时不在 drain 里记**，改由 `wait_for_proc`
            // 在返回 None 那一刻记一次。原实现只在这里记：drain 到期叫醒记一次；但
            // `wait_for_proc` 还有两条合法的期限早退（期限在登记前 / 登记后阻塞前就已过
            // ——宿主停顿或 tick 抢占都把 20ms 吃穿），那两支返回 None 却不涨计数 ⇒
            // `t_object_wait` 的「timeouts+1」假红（shard7 run-036 / run-122 两次逐字一致
            // `ret0 timeouts+0`）。TW_TASK 仍在这里记：`wait_for_task` 的 false 分不清
            // 超时与槽满/阻塞失败，没有调用方侧的统一出口。
            if w.kind.load(O::Relaxed) != TW_PROC {
                TW_TIMEOUTS.fetch_add(1, O::Relaxed);
            }
        }
        sat_dec(&TASK_ARMED, &TW_ARMED_FLOOR);
        let gidx = w.waiter.load(O::Relaxed) as usize;
        let tok = crate::sync::WaitToken { queue: TASK_QID, seq: w.seq.load(O::Relaxed) };
        // wake 失败**不再吞掉**：记一次违例。等待者可能还没 Blocked（登记与 block_current 之间
        // 那段窗口），此时槽已 WOKEN 而没人会再叫醒它 ⇒ 由 wait_slot_already_drained 那一支自救。
        if wake_task(gidx, tok) {
            woke = true;
        } else {
            TW_WAKE_MISS.fetch_add(1, O::Relaxed);
        }
        if st == TW_SIGNALLED {
            sat_dec(&TASK_WAKE_PENDING, &TW_PENDING_FLOOR);
        }
    }
    // 还有 armed 的等待者 ⇒ 调用方（idle）不能 hlt 睡死：停表时没有中断会来叫它，
    // 而时限要靠这里检查。返回 true 让 idle 改成有界自旋（上限就是那个时限）。
    (TASK_WAITERS.iter().any(|w| w.state.load(O::Acquire) == TW_ARMED), woke)
}

/// 登记一个等待槽。返回 (槽号, token)；槽满返回 None（调用方必须处理，不静默降级）。
fn task_wait_register(kind: u8, target: u32, me: usize, deadline: u64) -> Option<(usize, crate::sync::WaitToken)> {
    use core::sync::atomic::Ordering as O;
    for (i, w) in TASK_WAITERS.iter().enumerate() {
        if w.state
            .compare_exchange(TW_FREE, TW_CLAIMED, O::AcqRel, O::Relaxed)
            .is_ok()
        {
            let seq = TASK_WAIT_SEQ.fetch_add(1, O::Relaxed);
            w.kind.store(kind, O::Relaxed);
            w.target.store(target, O::Relaxed);
            w.waiter.store(me as u32, O::Relaxed);
            w.seq.store(seq, O::Relaxed);
            w.deadline.store(deadline, O::Relaxed);
            w.observed.store(0, O::Relaxed);
            w.state.store(TW_ARMED, O::Release);
            TASK_ARMED.fetch_add(1, O::AcqRel);
            TW_REGISTERED.fetch_add(1, O::Relaxed);
            return Some((i, crate::sync::WaitToken { queue: TASK_QID, seq }));
        }
    }
    TW_FULL.fetch_add(1, O::Relaxed);
    None
}

/// 读走结果并交回槽位。`None` = 这一槽不是"已唤醒"状态（不该发生，调用方按超时处理）。
fn task_wait_take(slot: usize) -> Option<u32> {
    use core::sync::atomic::Ordering as O;
    let w = &TASK_WAITERS[slot];
    let v = w.observed.load(O::Acquire);
    // §195 的不变量：**谁把槽转出 {ARMED,SIGNALLED} 谁减一次**。
    // ARMED：登记时 +1，这里减。SIGNALLED：信号时 ARMED 没减（它仍算武装）而 PENDING +1，
    // 所以这一支要减两个——旧写法只判 ARMED，于是"信号已置、调用方查条件成立自己收走"会漏减。
    // WOKEN：drain 已经减过，这里再减就违例（饱和减把它记成 floor 而不是回绕）。
    match w.state.swap(TW_FREE, O::AcqRel) {
        TW_ARMED => sat_dec(&TASK_ARMED, &TW_ARMED_FLOOR),
        TW_SIGNALLED => {
            sat_dec(&TASK_ARMED, &TW_ARMED_FLOOR);
            sat_dec(&TASK_WAKE_PENDING, &TW_PENDING_FLOOR);
        }
        _ => {}
    }
    Some(v)
}

/// 等一个进程收工（P6a）。返回 `Some(退出码)` 或 `None`（超时/槽满/不是可运行任务）。
/// **武装在前、查条件在后**，才不会丢唤醒（见 TW_ARMED 那段）：若信号在武装之前就置好了，
/// 下面那次查条件会看见并直接返回；若之后才置，发布方一定看得到已武装的槽。
/// 调用者必须是已登记的任务且不持任何锁；时限有界，超时返回 None **不升 L4**
/// （"目标永远不收工"是业务事实而不是契约违例，ADR-071 决策 1）。
pub fn wait_for_proc(proc_id: u16, deadline_cycles: u64) -> Option<u32> {
    let start = crate::tsc::now();
    let deadline = start.wrapping_add(deadline_cycles);
    let me = current_id();
    // 修复㉙：TW_TIMEOUTS 的「一次超时 = 一次计数」在这里收口（三条期限到期出口各记一次，
    // drain 那一侧对 TW_PROC 不再记）。定义：等待以**期限到期**收场（返回 None）的次数；
    // 槽满（TW_FULL 另有账）与 block_current 失败不算。
    loop {
        if crate::proc::proc_is_terminated(proc_id) {
            return Some(crate::proc::proc_exit_code(proc_id));
        }
        if crate::tsc::now().wrapping_sub(start) >= deadline_cycles {
            TW_TIMEOUTS.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let Some((slot, token)) = task_wait_register(TW_PROC, u32::from(proc_id), me, deadline) else {
            return None;
        };
        if crate::tsc::now().wrapping_sub(start) >= deadline_cycles {
            let _ = task_wait_take(slot);
            TW_TIMEOUTS.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        if crate::proc::proc_is_terminated(proc_id) {
            let _ = task_wait_take(slot);
            return Some(crate::proc::proc_exit_code(proc_id));
        }
        if !block_current(token) {
            let _ = task_wait_take(slot);
            return None;
        }
        if !wait_slot_already_drained(slot, me, token) {
            yield_now();
        }
        let _ = task_wait_take(slot);
        if crate::proc::proc_is_terminated(proc_id) {
            return Some(crate::proc::proc_exit_code(proc_id));
        }
        if crate::tsc::now().wrapping_sub(start) >= deadline_cycles {
            TW_TIMEOUTS.fetch_add(1, Ordering::Relaxed);
            return None;
        }
    }
}

/// 把创建者袋里"目标 AS = `as_slot`"的共享映射搬进子线程的袋（**P6b：进程级归属**）。
///
/// 为什么这样就够，不用新造一张进程级的表：`spawn_user` 就在**调用者那颗 CPU** 上建子线程，
/// 所以两个任务的 `owned` 在同一个 `RQ` 里 ⇒ **一次 RUNQ 就够**，不必嵌套两把同级锁
/// （8→8 是锁序违规）。搬完之后主人就是子线程：父先退不再带走子进程的代码/栈，
/// 而子线程死时由既有 `release_owned` 在锁外 drop（清叶子 + 还帧参考 + 放手 VA），
/// **一条新的释放路径都不用加**（ADR-027 的不变量原样保留）。
///
/// **先数清、确认装得下，再动手**：`push_item` 满了会就地 `drop`，而 `AsMap` 的 Drop 要取 VMM
/// 并等跨 CPU 回执 ⇒ 持 RUNQ 时做正是 ADR-047 决策 2 禁止的形状。所以这里预检容量，
/// 搬的过程**没有失败路径**，也不用那个会 drop 的入口。
pub fn adopt_asmaps(parent: usize, child: usize, as_slot: u16) -> Result<usize, mm::MmError> {
    if parent >= MAX_TASKS_TOTAL || child >= MAX_TASKS_TOTAL || parent == child {
        return Err(mm::MmError::Unsupported);
    }
    let cpu = cpu_of(parent);
    if cpu_of(child) != cpu {
        // 跨 CPU 就要两把同级 RUNQ ⇒ 违规。今天的调用点（16 号）保证同 CPU，
        // 这条闸是把那个前提变成显式拒绝，而不是靠"它恰好同 CPU"。
        return Err(mm::MmError::Unsupported);
    }
    let mut s = rq(cpu);
    let (psl, csl) = (slot_of(parent), slot_of(child));
    let mut n = 0usize;
    for it in s.tasks[psl].owned.items.iter() {
        if matches!(it, Some(OwnedItem::AsMap(m)) if m.as_slot() == Some(as_slot)) {
            n += 1;
        }
    }
    if s.tasks[csl].owned.count() + n > MAX_OWNED {
        return Err(mm::MmError::Unsupported);
    }
    let mut moved = 0usize;
    let mut w = 0usize;
    for i in 0..MAX_OWNED {
        let take = matches!(&s.tasks[psl].owned.items[i],
            Some(OwnedItem::AsMap(m)) if m.as_slot() == Some(as_slot));
        if take {
            let it = s.tasks[psl].owned.items[i].take();
            let cn = s.tasks[csl].owned.count();
            s.tasks[csl].owned.items[cn] = it;
            s.tasks[csl].owned.n.store(cn + 1, Ordering::Relaxed);
            moved += 1;
        } else if s.tasks[psl].owned.items[i].is_some() {
            // 压缩创建者那一侧的空洞，保持 items[0..n] 紧排（`count()` 与它的不变量）
            s.tasks[psl].owned.items[w] = s.tasks[psl].owned.items[i].take();
            w += 1;
        }
    }
    s.tasks[psl].owned.n.store(w, Ordering::Relaxed);
    Ok(moved)
}

/// 摘掉创建者袋里"目标 AS = `as_slot`"的共享映射，锁内取走、锁外退账并 Drop。
/// 18 号清理启动失败半成品时用：`adopt_asmaps` 没执行过的映射仍归父任务，
/// 只 reap 子 AS 不会把这些父袋条目交回来，重复启动会把父袋填满。
#[cfg(feature = "handles")]
pub fn discard_asmaps(parent: usize, as_slot: u16) -> usize {
    if parent >= MAX_TASKS_TOTAL {
        return 0;
    }
    let cpu = cpu_of(parent);
    let psl = slot_of(parent);
    let mut moved = 0usize;
    // ADR-899：不再按 MAX_OWNED 在栈上开整袋副本；逐个摘下、放锁后 Drop。
    // 每次只拿一个匹配项并压缩紧排（items[0..n] 全 Some），其它线程看到的 n 始终准确。
    loop {
        let item = {
            let mut s = rq(cpu);
            let n = s.tasks[psl].owned.count();
            let Some(idx) = (0..n).find(|&i| {
                matches!(&s.tasks[psl].owned.items[i],
                    Some(OwnedItem::AsMap(m)) if m.as_slot() == Some(as_slot))
            }) else {
                break;
            };
            let it = s.tasks[psl].owned.items[idx].take();
            let last = n - 1;
            if idx != last {
                s.tasks[psl].owned.items[idx] = s.tasks[psl].owned.items[last].take();
            }
            s.tasks[psl].owned.n.store(last, Ordering::Relaxed);
            it
        };
        if let Some(it) = item {
            moved += 1;
            // 83 号只退销毁 AS 时仍在页表里的页。这里撤掉的每块必须在此退一次。
            refund_asmap(&it);
            drop(it);
        } else {
            break;
        }
    }
    moved
}

/// 收掉一个进程的全部线程（P6b：18 `process_kill`；ADR-870/878：用户线程走 SIGKILL）。
///
/// **ADR-870**：有用户返回点的线程（`user` 标志）不再直接 `terminate_task`，而是
/// `signal::raise(gi, 9)` 生成待处理 SIGKILL（`raise` 会唤醒 `Blocked` 目标），
/// 等目标在下一次 ring3 返回点由 `deliver` 执行默认终止（`park_fields(137)`），
/// 再以 `yield_now` 同步等到 `Done`/`Free` 后计数。无 ring3 返回点的内部内核线程
/// （测试夹具）保留带 id 校验的同步 `terminate_task_if`。
///
/// **ADR-878**：删除约 3 秒（`hz*3` 周期）的超时强制兜底。18/29 对用户线程只做
/// 「投递 SIGKILL + 调度器驱动等待目标自己从 ring3 返回点收工」；等待期间不摘等待链、
/// 不对仍存活的用户线程调用 `terminate_task_if`。槽被回收复用则按快照 `Task::id`
/// 判定旧任务已结束，绝不触碰新住户。没有 ring3 返回点的任务本来就不走这条分支
/// （内核线程同步收槽）；若某用户线程永远不返回 ring3，那是不变量被破坏，18/29 会
/// 保持等待而不是凭墙钟猜测它已死。
///
/// 批次边界（`KILL_BATCH=64`）仍是栈数组上限（ADR-179 的 16 KiB 栈教训）。
pub fn kill_process_threads(proc_id: u16) -> usize {
    if proc_id == crate::proc::NO_PROC {
        return 0;
    }
    const KILL_BATCH: usize = 64;
    let mut gids = [0u16; KILL_BATCH];
    let mut ids = [0u32; KILL_BATCH];
    let mut pend_g = [0u16; KILL_BATCH];
    let mut pend_id = [0u32; KILL_BATCH];
    #[cfg(feature = "fault-kill-single-batch")]
    let passes = 1;
    #[cfg(not(feature = "fault-kill-single-batch"))]
    let passes = MAX_TASKS_TOTAL / KILL_BATCH + 1;
    // Done 只是任务自己标了收工，资源（映射/页额度/句柄）要等抢占点的 `reap`
    // 转成 Free 才真正归还；只有 Free 或槽已换住户才算「 gone」，这样 18/29
    // 返回前页额度和映射已经按旧 terminate_task 的同步语义退干净。
    let task_gone = |gi: usize, id: u32| -> bool {
        id_of(gi) != id || state_of(gi) == TaskState::Free
    };
    let mut killed = 0usize;
    for _ in 0..passes {
        let mut n = 0usize;
        for gi in 0..MAX_TASKS_TOTAL {
            if proc_id_of(gi) == proc_id
                && matches!(state_of(gi), TaskState::Running | TaskState::Runnable | TaskState::Blocked(_))
            {
                if n < gids.len() {
                    gids[n] = gi as u16;
                    ids[n] = id_of(gi);
                    n += 1;
                }
            }
        }
        if n == 0 {
            break;
        }
        let mut np = 0usize;
        for i in 0..n {
            let gi = gids[i] as usize;
            let id = ids[i];
            // ADR-870：有用户返回点的任务（`user` 标志，spawn_user 建的任务即使
            // 尚未绑地址空间也有 ring3 帧）走 SIGKILL；内部内核线程没有 ring3 返回点，
            // 保留带 id 校验的同步收槽。
            if !is_user(gi) {
                // 内核线程没有 ring3 返回点（signal 模块头：内核任务没有信号），
                // 同步收槽并做 id 校验，避免快照后被复用误杀新住户。
                if terminate_task_if(gi, id) || task_gone(gi, id) {
                    killed += 1;
                }
                continue;
            }
            // 生成 SIGKILL：raise 内置 wake_blocked_task，阻塞任务立即转 Runnable。
            let _ = signal::raise(gi, 9);
            if task_gone(gi, id) {
                killed += 1;
                continue;
            }
            if np < pend_g.len() {
                pend_g[np] = gi as u16;
                pend_id[np] = id;
                np += 1;
            }
        }
        for j in 0..np {
            let gi = pend_g[j] as usize;
            let id = pend_id[j];
            // ADR-878：没有墙钟超时，也没有对存活用户线程的强制收槽。调度器让目标跑到
            // 下一次 ring3 返回点，由 deliver 的 SIGKILL 默认动作自己 park/reap。
            while !task_gone(gi, id) {
                yield_now();
                core::hint::spin_loop();
            }
            killed += 1;
        }
        #[cfg(feature = "fault-kill-single-batch")]
        break;
        #[cfg(not(feature = "fault-kill-single-batch"))]
        if n < KILL_BATCH {
            break;
        }
    }
    killed
}

/// 等一条任务收工（P6a 把 P3 的轮询版换成真阻塞）。语义与原来一致：
/// 目标变成 `Done`/`Free` 返回 true，超时返回 false。**没有任务上下文时退回有界轮询**
/// （启动早期还没 `init_boot_task` 的调用方今天的形状），不静默假装等过。
pub fn wait_for_task(target: usize, deadline_cycles: u64) -> bool {
    let t0 = now_cycles();
    let deadline = t0.wrapping_add(deadline_cycles);
    let me = current_id();
    let installed = me < MAX_TASKS_TOTAL
        && !matches!(state_of(me), TaskState::Free);
    if !installed {
        loop {
            if matches!(state_of(target), TaskState::Done | TaskState::Free) {
                return true;
            }
            if now_cycles().wrapping_sub(t0) > deadline_cycles {
                return false;
            }
            yield_now();
        }
    }
    let Some((slot, token)) = task_wait_register(TW_TASK, target as u32, me, deadline) else {
        return false;
    };
    if matches!(state_of(target), TaskState::Done | TaskState::Free) {
        let _ = task_wait_take(slot);
        return true;
    }
    // 负样本（§194）：**只撑大窗口，不改任何语义**。这段自旋不持锁、不分配、不动中断牌，
    // 有界（约 6ms @3.2GHz），正常构建里整段不存在（`#[cfg]` 不是 `cfg!`，产物逐字节不变）。
    // 预期：目标在窗口里收工 ⇒ 唤醒被提前投递并丢弃 ⇒ 下面 block_current 之后永久停住。
    #[cfg(feature = "fault-wait-race")]
    {
        // 窗口入口计数：没有这个数，"注入没挂"可能只是**注入变空转了**（§193 的教训）。
        crate::log_info!("wait-race: 进入窗口 target={} 槽={}", target, slot);
        let t = crate::tsc::now();
        while crate::tsc::now().wrapping_sub(t) < 20_000_000 {
            core::hint::spin_loop();
        }
    }
    if !block_current(token) {
        let _ = task_wait_take(slot);
        return false;
    }
    // §195：槽若已被 drain 消费（唤醒提前投递给了还没 Blocked 的我们），**不能 yield**。
    if wait_slot_already_drained(slot, me, token) {
        // 只在注入构建里打：这一支被走到就是"窗口真被碰上且自救成功"的直接证据。
        // 正常构建里整段不存在 ⇒ 串口量与日志契约一字不动（P4 那把尺子不受影响）。
        #[cfg(feature = "fault-wait-race")]
        {
            let (miss, af, pf) = task_wait_health();
            crate::log_info!("wait-race: 提前投递的唤醒已自救 miss={} armed_floor={} pending_floor={}", miss, af, pf);
        }
        return !matches!(task_wait_take(slot), Some(0) | None);
    }
    yield_now();
    !matches!(task_wait_take(slot), Some(0) | None)
}

/// 把当前任务标成 Done：之后 `pick_next` 不会再选它。
///
/// 这里直接写非原子的 `state` 字段是有意的简化，但前提已经换成一条更窄的论证：
/// **本 CPU 的队列只由本 CPU 碰**（见 `QueueCell` 的 SAFETY），写它的任务上下文与
/// 读它的 ISR 在同一 CPU 上，而 ISR 只能在 IF=1 时到达——两件事不会同时发生。
/// 跨 CPU 读（`state_of`）只是观测快照，不参与决策。
pub fn finish_current() {
    let me = current_id();
    let cpu = cpu_of(me);
    let slot = slot_of(me);
    // 状态、REAP 牌与等待信号必须在同一个 RUNQ 临界区里发布（grind #6）：
    // 旧写法先解锁置 Done、再锁外 mark/发信号；timer 若在这两句之间抢占，已 Done
    // 的任务会被换下且永不恢复，mark/信号丢失 ⇒ 等待者永久停住、回收也看不见它。
    let child_parent = {
        let mut s = rq(cpu);
        let pid = s.tasks[slot].proc_id;
        let child_parent = if pid != crate::proc::NO_PROC {
            s.tasks[slot].proc_id = crate::proc::NO_PROC;
            crate::proc::proc_thread_exited(pid, 0)
        } else {
            None
        };
        // W3 P3：先置结局再摘牌（同 trampoline 那条理由）。
        s.tasks[slot].state = TaskState::Done;
        // 正常收工也要登记待收。此刻它还是 current，reap 会重新置脏并跳过这条栈；
        // 换人后的下一次抢占点再收，既不是立刻收，也不靠覆盖计数记住这件事。
        REAP_SIGNAL[cpu].mark();
        // P6a：先置 signal 再发布等待者。这里只原子写，真唤醒在抢占点的 need 闸之后做
        // （收工出口可能在持锁的故障路径上）。proc_thread_exited 与 task_wait_signal
        // 都是纯原子写、不取锁，所以与 state=Done 同处临界区不改变锁序。
        task_wait_signal(TW_TASK, me as u32, 1);
        if pid != crate::proc::NO_PROC {
            task_wait_signal(TW_PROC, u32::from(pid), 1);
        }
        child_parent
    };
    notify_child_exit(child_parent);
}

/// **被杀**那条路径的"标结束"：`finish_current` 做的事 + 登记一次待回收。
/// 为什么不合并成一个：登记之后下一次抢占点会把这槽归化成 Free 并放手它名下的映射——
/// 对牵资源的用户任务正是我们要的（不登记就是静默的漏）；而跑完的**内核**任务也带着一条
/// 内核栈，合并会让 `KT_PREEMPT` 那几条"事后读这格发生过什么"的判据在观测之前就被清掉。
/// 内核任务的槽位回收本身是欠账（要连同"谁来读走这份记录"一起改）：见 BACKLOG ⑫ 与 M4 那节。
pub fn kill_current() {
    kill_current_code(1);
}

/// 带退出码终止当前任务；SIGPIPE 默认动作使用 128+13。
pub fn kill_current_code(exit_code: u32) {
    kill_current_code_with(exit_code, false);
}

/// ADR-879：默认 `Action::Core` 终止入口 —— 退出码不变，子退出事件携带 `dumped=true`。
pub fn kill_current_dumped_code(exit_code: u32) {
    kill_current_code_with(exit_code, true);
}

fn kill_current_code_with(exit_code: u32, dumped: bool) {
    let me = current_id();
    let cpu = cpu_of(me);
    let slot = slot_of(me);
    // 与 finish_current 同一发布纪律：Done / REAP 牌 / 等待信号同处一个临界区，
    // 不留“状态已可见、牌还没置”的抢占窗口（grind #6 的 t_reap_premise 同形）。
    let child_parent = {
        let mut s = rq(cpu);
        let pid = s.tasks[slot].proc_id;
        let child_parent = if pid != crate::proc::NO_PROC {
            s.tasks[slot].proc_id = crate::proc::NO_PROC;
            crate::proc::proc_thread_exited_ex(pid, exit_code, dumped)
        } else {
            None
        };
        s.tasks[slot].state = TaskState::Done;
        REAP_SIGNAL[cpu].mark();
        task_wait_signal(TW_TASK, me as u32, 1);
        if pid != crate::proc::NO_PROC {
            task_wait_signal(TW_PROC, u32::from(pid), 1);
        }
        child_parent
    };
    notify_child_exit(child_parent);
}

/// 第 i 个任务登记归属哪个 CPU。用例用它核对 `gidx/cpu_of/slot_of` 这组算术：
/// 队列拆成 per-CPU 之后，"全局下标"与"队列内下标"这对关系是新的接缝，
/// 写错的现场是某个任务永远不被调度或两个核抢同一个任务。
pub fn on_cpu_of(i: usize) -> Option<usize> {
    if i >= MAX_TASKS_TOTAL {
        return None;
    }
    // SAFETY: 只读快照，理由同 `current_of`
    Some(unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].cpu() })
}

/// 第 i 个任务的栈区间与"有没有 guard page"。用例要靠它验证 §6.4 那条不变量。
pub fn stack_bounds(i: usize) -> Option<(u64, u64, bool)> {
    if i >= MAX_TASKS_TOTAL {
        return None;
    }
    // SAFETY: 只读快照，理由同 `current_of`
    let t = unsafe { &(*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)] };
    if t.stack_lo == 0 {
        return None;
    }
    Some((t.stack_lo, t.stack_hi, t.guarded))
}

/// 第 i 个任务的**内核栈栈顶**（= 换入它时该装进 `TSS.rsp0` 的那个值）。
///
/// 与 `stack_bounds` 分开是因为两件事不是一回事：用户任务的 `stack_*` 描述的是
/// 它的**用户栈**（在用户半区），而 rsp0 用的是内核栈；把两者混成一个区间，
/// "ring3 栈溢出打在 guard 页上"与"陷入内核落在哪"就没法分别验证了。
pub fn kstack_top_of(i: usize) -> Option<u64> {
    if i >= MAX_TASKS_TOTAL {
        return None;
    }
    // SAFETY: 只读快照，理由同 `current_of`
    let t = unsafe { &(*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)] };
    if t.kstack_hi == 0 {
        return None;
    }
    Some(t.kstack_top)
}

pub fn state_of(i: usize) -> TaskState {
    if i >= MAX_TASKS_TOTAL {
        return TaskState::Free;
    }
    // SAFETY: 只读快照，理由同 `current_of`
    unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].state }
}

/// 改一条**已停住**的用户线程的首参（首帧 `rdi` = 第 10 格）。`process_start` 第④步用：
/// 回填完 `StartupInfo` 之后才把它的 VA 交给子线程，然后 `wake_task` 放它跑。
/// 只许对 `Blocked` 的槽做：Runnable/Running 的帧可能正被出口路径读，改它就是数据竞争。
pub fn set_thread_arg(gidx: usize, arg: u64) -> bool {
    if gidx >= MAX_TASKS_TOTAL {
        return false;
    }
    let cpu = cpu_of(gidx);
    let s = rq(cpu);
    write_blocked_register(&s.tasks[slot_of(gidx)], StartRegister::Argument(arg))
}

enum StartRegister {
    Argument(u64),
    #[cfg(feature = "handles")]
    KillLanding,
}

// 两个调用点都持 RUNQ，在发布 Runnable 之前完成写入。
fn write_blocked_register(task: &Task, register: StartRegister) -> bool {
    if !matches!(task.state, TaskState::Blocked(_)) || !task.user || task.frame == 0 {
        return false;
    }
    let (word, value) = match register {
        StartRegister::Argument(arg) => (RDI_WORD, arg),
        #[cfg(feature = "handles")]
        StartRegister::KillLanding => (RIP_WORD, user::TRAMPOLINE_VA),
    };
    // SAFETY: spawn_user_inner 在该任务内核栈顶构造 8 字节对齐的 TrapFrame。
    // 只写帧内的一个 u64（rdi 或 rip）。持 RUNQ 且目标 Blocked，换入和回收都不能并发。
    unsafe { core::ptr::write_volatile((task.frame as *mut u64).add(word), value) };
    true
}

/// 这个槽位是不是用户态任务（P3a-2 的收尾不变量要用它区分"内核工人"与"容器任务"）。
/// 与 `state_of` 同样是只读快照，不参与调度决定。
pub fn is_user(i: usize) -> bool {
    if i >= MAX_TASKS_TOTAL {
        return false;
    }
    // SAFETY: 只读快照，理由同 `current_of`
    unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].user }
}

/// 这个槽位是不是**显式登记的常驻工人**（启动/空闲上下文、兜底 idle、AP 工人）。
/// 收尾判据用它把豁免范围从"所有内核任务"收到"名单里这几个"（ADR-050 未决 1 的另一半）。
/// 与 `is_user` 同样是只读快照，不参与调度决定，也不取队列锁（取锁会引入
/// "BSP 等 AP 的 RUNQ"这种跨核等待，ADR-047 决策 2 禁止的就是这个形状）。
pub fn is_resident(i: usize) -> bool {
    if i >= MAX_TASKS_TOTAL {
        return false;
    }
    // SAFETY: 只读快照，理由同 `current_of`
    unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].resident }
}

/// W3 P3：把一个已 spawn 的任务挂到进程上（用例用；将来 P5 的 `thread_create` 走同一条登记）。
///
/// 返回 `false` = 没挂上，调用方必须当成失败处理。两种拒绝：
/// - 目标不在**本 CPU** 的队列上：`QueueCell` 的论证是"每 CPU 的队列只由本 CPU 写"（ADR-047 决策 2），
///   跨 CPU 写要等远程登记那套一起重做；
/// - 目标已经不是 Ready：它在我们登记之前就跑完了 ⇒ 收工边走的是 `NO_PROC`，线程计数减不到，
///   这时候静默返回会让等待方一直空转到超时。
pub fn set_proc_id(i: usize, pid: u16) -> bool {
    if i >= MAX_TASKS_TOTAL || cpu_of(i) != crate::arch::x86_64::cpu::self_slot() {
        return false;
    }
    let mut s = my_rq();
    if !matches!(s.tasks[slot_of(i)].state, TaskState::Runnable | TaskState::Running | TaskState::Blocked(_)) {
        return false;
    }
    s.tasks[slot_of(i)].proc_id = pid;
    true
}

/// 把一件资源挂到**当前任务**名下（syscall 路径用；退出时由 `reap`/`release_owned` 放手）。
/// 满了**先放 RUNQ 再丢**：`AsMap` 的 Drop 要取 VMM 并等别的 CPU 的 shootdown 回执，
/// 持着队列锁做那件事正是 ADR-047 决策 2 禁止的形状（`push_item` 的就地丢弃只在装载路径用）。
pub fn own_current(item: OwnedItem) -> Result<(), mm::MmError> {
    let me = current_id();
    let mut s = my_rq();
    if s.tasks[slot_of(me)].owned.append_start(1).is_none() {
        drop(s);
        refund_asmap(&item); // 已放 RUNQ 才退账（它要取 VMM）
        drop(item);
        return Err(mm::MmError::Unsupported);
    }
    s.tasks[slot_of(me)].owned.push_item(item)
}

/// 把一批共享映射一次性挂到当前任务名下。
///
/// 表面对象按 16 页拆成多条 `AspaceMapping`。逐条调用 `own_current` 时，
/// 袋子在中途满掉会留下此前已经交进去的映射，调用方无法再把它们和本次
/// 失败原子地撤回。这里先检查整批容量，再在同一把 RUNQ 锁内搬入所有条目。
/// 失败时保留调用方的整个批次，由调用方在锁外退还本次额度并撤映射。
#[cfg(feature = "handles")]
fn own_current_asmaps(blocks: &mut alloc::vec::Vec<mm::AspaceMapping>) -> Result<(), mm::MmError> {
    let me = current_id();
    let mut s = my_rq();
    let owned = &mut s.tasks[slot_of(me)].owned;
    let start = owned.append_start(blocks.len()).ok_or(mm::MmError::Unsupported)?;
    let end = start + blocks.len();
    // 从这里到发布计数只移动所有权。Vec 的堆缓冲由调用方在放锁后释放。
    for (dst, m) in owned.items[start..end].iter_mut().zip(blocks.drain(..)) {
        *dst = Some(OwnedItem::AsMap(m));
    }
    owned.n.store(end, Ordering::Relaxed);
    Ok(())
}

/// 当前任务登记的 AS 槽（ADR-193）。
///
/// 与 `as_slot_of_cr3(our_cr3())` 的区别：后者读**硬件 CR3**，前者读**任务记录**。
/// mmap 这类「在内核上下文里替用户登记 VA」的路径必须用后者 —— 那时 CR3 可能还是内核表。
///
/// 返回 `None` = 当前任务没有 AS（boot 任务）或越界。
pub fn current_as_slot() -> Option<u16> {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    let gi = current_of(cpu);
    if gi >= MAX_TASKS_TOTAL {
        return None;
    }
    // SAFETY: 只读快照，理由同 `current_of`。
    let s = unsafe { (*RQ[cpu].data.get()).tasks[slot_of(gi)].as_slot };
    if s == NO_ASPACE {
        None
    } else {
        Some(s)
    }
}



/// 把一个任务登记到某个 AS 上（W3 P5b；用例用，P5c 的 `thread_create` 走同一条）。
/// **在这里查一次根表并缓存**，换人时就不再取 VMM。只允许本 CPU 的活任务（同 `set_proc_id`）。
pub fn set_aspace(i: usize, slot: u16) -> bool {
    if i >= MAX_TASKS_TOTAL || cpu_of(i) != crate::arch::x86_64::cpu::self_slot() {
        return false;
    }
    let pml4 = if slot == NO_ASPACE { 0 } else { mm::aspace_pml4_of(slot).unwrap_or(0) };
    set_aspace_root(i, slot, pml4)
}

/// 写入已在 spawn 前校验的 PML4；thread_create 用它避免新任务可运行后再等 VMM。
pub(crate) fn set_aspace_root(i: usize, slot: u16, pml4: u64) -> bool {
    if i >= MAX_TASKS_TOTAL || cpu_of(i) != crate::arch::x86_64::cpu::self_slot() {
        return false;
    }
    if slot != NO_ASPACE && pml4 == 0 {
        return false;
    }
    let mut s = my_rq();
    if !matches!(s.tasks[slot_of(i)].state, TaskState::Runnable | TaskState::Running | TaskState::Blocked(_)) {
        return false;
    }
    s.tasks[slot_of(i)].as_slot = slot;
    s.tasks[slot_of(i)].as_pml4 = pml4;
    true
}

/// 读一个任务的 AS 归属（只读快照，判据用）。
pub fn aspace_of(i: usize) -> u16 {
    if i >= MAX_TASKS_TOTAL {
        return NO_ASPACE;
    }
    // SAFETY: 只读快照，理由同 `current_of`
    unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].as_slot }
}

/// 读一个任务的 proc_id（只读快照）。
/// 这个任务槽**当前住户**的 `Task::id`（快照读，理由同 `state_of`）。
/// `id` 由全局 `NEXT_ID` 单调发号，所以"旧 id 撞上新一任住户"在回绕前不可能发生。
pub fn id_of(i: usize) -> u32 {
    if i >= MAX_TASKS_TOTAL {
        return 0;
    }
    // SAFETY: 只读快照，理由同 `state_of`
    unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].id }
}

/// 线程句柄的活性判据（P5c-1）：`Free` 槽或 id 对不上都算"没有这条线程"。
/// 语义是**保守拒绝**，不是"活着"的完备证明：判为真之后它仍可能立刻退出，
/// 那由 `state_of` 的调用方各自处理（本函数不改任何状态）。
pub fn thread_live(gidx: usize, id: u32) -> bool {
    id != 0 && id_of(gidx) == id && state_of(gidx) != TaskState::Free
}

pub fn proc_id_of(i: usize) -> u16 {
    if i >= MAX_TASKS_TOTAL { return crate::proc::NO_PROC; }
    // SAFETY: 只读快照，理由同 `current_of`
    unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].proc_id }
}

pub fn runs_of(i: usize) -> u64 {
    if i >= MAX_TASKS_TOTAL {
        return 0;
    }
    // SAFETY: 只读快照，理由同 `current_of`
    unsafe { (*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)].runs }
}

/// ADR-829：第 i 个任务累计占用 CPU 的 TSC 周期（任务监视器的 CPU 时间记账接口）。
///
/// - `busy_tsc` 在每次换出时累加 `t0 - switch_tsc`；当前正在运行的任务把「上次换入至今」
///   也加上（`now_tsc` 由调用方给出，本函数不引用 `time` 模块，避免在 ADR-044 的
///   `sched->time` 环内边上多出一个引用站点）。
/// - `switch_tsc == 0`（从未被换入）或越界 ⇒ 0 / 只返回已累计部分。
/// - 只读快照（与 `state_of` 同形，不取 RUNQ）；不改变任何调度语义。
pub fn task_cpu_cycles(i: usize, now_tsc: u64) -> u64 {
    if i >= MAX_TASKS_TOTAL {
        return 0;
    }
    // SAFETY: 只读快照，理由同 `current_of`（逐字段读，不整体复制 Task）
    let (busy, sw, state) = unsafe {
        let t = &(*RQ[cpu_of(i)].data.get()).tasks[slot_of(i)];
        (t.busy_tsc, t.switch_tsc, t.state)
    };
    let mut c = busy;
    if state == TaskState::Running && sw != 0 {
        c = c.saturating_add(now_tsc.saturating_sub(sw));
    }
    c
}

/// 在本 CPU 的队列里选下一个。参数与返回值都是**全局任务下标**。
/// 队列已经是 per-CPU 的，所以这里只可能在自己那 `MAX_TASKS` 格里转；
/// `on_cpu` 那道过滤因此是**双重保险**而不是唯一防线——它同时把"迁移还没做"
/// 变成一条可检查的不变量（`t_percpu_queues` 就是数这个）。
fn pick_next(prev: usize, cpu: usize) -> usize {
    let mut s = rq(cpu);
    let idle = idle_of(cpu);
    let start = (slot_of(prev) + 1) % MAX_TASKS;
    // ADR-764：被唤醒的任务优先拿到下一次调度决策。只在位图非空时走这段；
    // 空位图时与旧轮转逐字同序（P1 的最小扰动）。位图按轮转序扫描，挑中即清，
    // 所以一次唤醒只买一次优先、多个被唤醒者之间仍按轮转序不饿死；陈旧位
    // （槽已终止/复用但位还挂着）在这里顺手清掉并跳过。
    if s.wake_bits.iter().any(|w| *w != 0) {
        for k in 0..MAX_TASKS {
            let slot = (start + k) % MAX_TASKS;
            let word = slot / 64;
            let bit = 1u64 << (slot % 64);
            if s.wake_bits[word] & bit == 0 {
                continue;
            }
            s.wake_bits[word] &= !bit;
            let gi = gidx(cpu, slot);
            if gi != idle && s.tasks[slot].state == TaskState::Runnable && s.tasks[slot].cpu() == cpu {
                return gi;
            }
        }
    }
    // 第一遍：**排除 idle** 的轮转。这样只要还有真任务可跑，行为与 P3b-2 之前逐字相同，
    // 既有轮转判据与 P1 的样本形状都不受扰动（ADR-051 影响一节要求的"最小扰动"）。
    for k in 0..MAX_TASKS {
        let slot = (start + k) % MAX_TASKS;
        let gi = gidx(cpu, slot);
        if gi != idle && s.tasks[slot].state == TaskState::Runnable && s.tasks[slot].cpu() == cpu {
            return gi;
        }
    }
    // 第二遍：**只有 prev 自己已经不再可运行时**才回落 idle。
    // 要治的形状是"已标 Done/Free 却仍占着 CPU"：返回 prev 会让它永远不被换下，
    // 于是 `reap` 的 `skip = current` 永远跳过它、资源永不回账（BACKLOG 144）。
    // 反过来，prev 还活着（Runnable/Running）时返回 prev 是**正确且安全**的：
    // 它继续跑，不依赖 tick 才能回来。若无条件回落 idle，一个活任务在关窗口/停表时
    // 让出就会被切到 idle 而再也回不来——那正是 §111 那一类挂死，等于自己造一个新的。
    let prev_live = matches!(s.tasks[slot_of(prev)].state, TaskState::Runnable | TaskState::Running);
    if !prev_live && idle != usize::MAX && idle != prev && slot_of(idle) < MAX_TASKS {
        let sl = slot_of(idle);
        if s.tasks[sl].state == TaskState::Runnable && s.tasks[sl].frame != 0 {
            return idle;
        }
    }
    prev
}

/// 抢占点。由 `aurora_trap_entry` 在出口之前调用；`frame` 就是本次中断压在
/// 当前任务栈上的 `TrapFrame` 地址。若发生切换，本函数**不返回**
/// （它变成 `context_load`， iretq 进另一个任务）。
pub unsafe fn preempt_point(frame: u64, cpu: usize) {
    // 不跑调度器的 CPU 直接把标志倒掉再返回。今天 AP 的中断根本不经过这里
    // （`isr_stub_cpu_timer` 是独立快路径），这条判断是给"把 AP 接进调度"留的
    // 显式闸门，而不是靠"它恰好没被调用"这种隐式事实。
    // **回收点在这里，不在退出函数里**。任务自己结束的那一刻，它正站在要交出去的
    // 那条内核栈上（`SYS_EXIT` 走的就是它的上下文），当场解映射 = 下一次访存就故障
    // = ring0 故障 = 按 §9.2 升 L4。能安全放手的时刻只有一个：本 CPU 上跑的已经不是它。
    // 抢占点每轮都路过这里，先读脏位（为 false 时不做队列扫描）。
    if REAP_SIGNAL[cpu].is_pending() {
        reap(cpu);
    }
    if !crate::arch::x86_64::cpu::runs_sched(cpu) {
        FLAGS[cpu].need.store(false, Ordering::Relaxed);
        return;
    }
    if !FLAGS[cpu].need.load(Ordering::Acquire) {
        return;
    }
    // ADR-255：OpenSpinLock guard 留在当前栈上，持锁期间换出会让 Drop 永远不执行。
    // 设备等待仍允许中断，但这里只让出 CPU 的动作必须等 guard 归零后再做。
    if crate::sync::open_lock_depth(cpu) != 0 {
        crate::sync::note_open_lock_switch_defer();
        FLAGS[cpu].need.store(false, Ordering::Relaxed);
        return;
    }
    // P6：扫定时器轮。**必须在 need 闸之后**：need 只由 tick/resched IPI 立，而那些只在
    // IF=1 时被取走 ⇒ 被中断的上下文不可能持着锁。放在闸之前会让**每次异常出口**都扫轮，
    // 包括持 VMM(20) 时发生的同步 #PF ⇒ `锁序违规 外层 rank=20 本次 rank=6`（实测 3/3 39）。
    // 仍在取 RUNQ 之前，所以嵌套方向是 TIMER(6) -> RUNQ(8)，与锁序表一致。
    wheel_tick(cpu);
    // P6a：任务/进程等待的唤醒与超时也在这里做，同一条安全论证（need 闸之后 ⇒ 被中断的上下文不持锁）
    let _ = task_wake_tick();
    let t0 = crate::tsc::now();
    let me = current_of(cpu);
    let mslot = slot_of(me);
    let termination_pending = {
        let mut s = rq(cpu);
        s.tasks[mslot].take_termination_pending()
    };
    if termination_pending {
        let _ = terminate_task(me);
        mark_need(cpu);
    }
    // 这里只问"异常帧是不是就在当前任务的栈上"，**不问它的 state**：
    // 一个已经自己标成 Done 的任务仍然正占着 CPU，必须照样能被换下去，
    // 否则它就永久霸占处理器（实测：boot 任务再也不被调度，整机挂死）。
    // "在 CPU 上"和"可被调度"是两件事，之前把它们混成了同一个字段。
    let on_my_stack = {
        let s = rq(cpu);
        let t = &s.tasks[mslot];
        t.kstack_lo != 0 && frame >= t.kstack_lo && frame < t.kstack_hi
    };
    if !on_my_stack {
        FLAGS[cpu].need.store(false, Ordering::Relaxed);
        return;
    }
    // 判据是"有没有别的可调度任务"（下面靠 pick_next 返回自身来体现），
    // 不是"active 数量 >= 2"。用后者会死锁在这个位置：
    // 一个已经 Done 的任务还占着 CPU，而 active 只数 Runnable/Running，
    // 于是 done 任务永远不被换下、等待中的任务永远回不来（实测就是这样挂死的）。
    let next = pick_next(me, cpu);
    if next == me {
        FLAGS[cpu].need.store(false, Ordering::Relaxed);
        return;
    }
    let nslot = slot_of(next);
    // 换入所需的字段全部在同一把 RUNQ 锁里复核并快照，锁外不再回读任务槽。
    // pick_next 放锁到换入之间，目标可能被另一个 CPU `terminate_task` 掉
    // （state=Free, frame=0）；旧写法在锁外再读 frame，会以 resume=0 调
    // context_load，在 if_patch 处写 0xa0 触发内核 #PF。锁内复核后要么提交，
    // 要么放弃这次换人；提交后 s.current==next，terminate 走 on_cpu_now 延迟回收，
    // 栈与 XSAVE 区保持有效直到下一次抢占点。
    let (next_as, next_slot, resume, force_if_open, prev_xsave, next_xsave, next_fs) = {
        let mut s = rq(cpu);
        if s.tasks[nslot].state != TaskState::Runnable
            || s.tasks[nslot].frame == 0
            || s.tasks[nslot].cpu() != cpu
        {
            FLAGS[cpu].need.store(false, Ordering::Relaxed);
            return;
        }
        let next_as = s.tasks[nslot].as_pml4;
        let next_slot = s.tasks[nslot].as_slot;
        let resume = s.tasks[nslot].frame;
        let force_if_open = s.tasks[nslot].user || s.tasks[nslot].never_ran;
        let next_xsave = (s.tasks[nslot].xsave_pa, s.tasks[nslot].xsave_pages, s.tasks[nslot].user);
        let prev_xsave = (s.tasks[mslot].xsave_pa, s.tasks[mslot].xsave_pages, s.tasks[mslot].user);
        // 只有 Running 才降级成 Runnable。**不能**把 Done 又改回 Runnable：
        // 收工后的任务还在自己最后那段 spin 循环里，而它是带 IF=1 跑上来的，
        // 于是"标记完成 → 被时钟抢占 → 又被复活"会永远循环，
        // 且最后一个持有 CPU 的任务会永久霸占 CPU（实测：整个测试挂死）。
        if s.tasks[mslot].state == TaskState::Running {
            s.tasks[mslot].state = TaskState::Runnable;
        }
        s.tasks[mslot].frame = frame; // 换回来时从这个异常帧继续出口路径
        // §481：从这里起它有了**真实的中断帧**，下次被换入时 `iretq` 会把 IF 装回来，
        // 不再需要「首次运行强制开窗」那个补丁。
        s.tasks[mslot].never_ran = false;
        // ADR-829：换出记账——本任务这一段在 CPU 上的周期数 = t0 - 上次换入时刻。
        // switch_tsc == 0 表示开机以来尚未被换入过（boot 上下文首段），不计入，如实记为边界。
        let prev_sw = s.tasks[mslot].switch_tsc;
        if prev_sw != 0 {
            s.tasks[mslot].busy_tsc = s.tasks[mslot].busy_tsc.saturating_add(t0.saturating_sub(prev_sw));
        }
        s.tasks[mslot].left_tsc = t0;
        s.current = next;
        s.tasks[nslot].state = TaskState::Running;
        s.tasks[nslot].runs += 1;
        // ADR-829：换入记账（同一 t0，纯记账，不改调度判据）。
        s.tasks[nslot].switch_tsc = t0;
        // 换入用户任务要同时装 TSS.rsp0：ring3→ring0 硬件靠它找内核栈，
        // 装错或没装的下场是 #DF（rsp 从 0 开始压帧）。
        // 这条写在 P1 的被测区间之内——§7.2 说"CR3 写与 TSS RSP0 更新在 Rust 侧"，
        // 那这条代价就该被 P1 数到，而不是藏到区间外面去美化数字。
        if s.tasks[nslot].user {
            let top = s.tasks[nslot].kstack_top;
            trap::set_rsp0(cpu, top);
            RSP0_WRITES.fetch_add(1, Ordering::Relaxed);
        }
        // 认栈溢出（ADR-760 第三十三片）：不管换入的是用户任务还是内核任务，
        // 都把"当前任务的栈区间"发布到 per-CPU 快照上。`#DF` 那条路径不能
        // 拿 RUNQ 锁（它可能就是在锁里爆的），所以只能在换人这里无锁地摆好。
        // 位置在锁内：与 `kstack_lo/hi` 的其余写入同源，出了锁就分不清
        // "这一份属于换入前还是换入后的任务"。
        trap::set_kstack_range(cpu, s.tasks[nslot].kstack_lo, s.tasks[nslot].kstack_hi);
        // ADR-893 S2.5b：换出存当前 FS（live MSR），换入读下一任务 FS。仅 dynlink 档
        // （TLS 用 FS）；其余档不碰 FS，避免给每次换人加 rdmsr/wrmsr 开销与干扰。
        #[cfg(feature = "dynlink")]
        FS_BASE[mslot].store(crate::arch::x86_64::cpu::rdmsr(crate::arch::x86_64::cpu::MSR_FS_BASE), Ordering::Relaxed);
        #[cfg(feature = "dynlink")]
        let next_fs = FS_BASE[nslot].load(Ordering::Relaxed);
        #[cfg(not(feature = "dynlink"))]
        let next_fs = 0u64;
        (next_as, next_slot, resume, force_if_open, prev_xsave, next_xsave, next_fs)
    };
    // W3 P5b（ADR-075 决策 2）：换入谁的表就与**实际 CR3** 比，相同不写（A2 的"不同才写"）。
    // **不拿 prev 任务的记录来比**：登记（`set_aspace`）只改记录、不改 CR3，所以"当前任务的记录"
    // 与实际 CR3 可以不一致；按记录比会漏写，实测后果是工人跑在内核表上读它自己 AS 的 VA
    // ⇒ ring0 `#PF cr2=0x200000000 err=0x0` 升 L4。`aspace_switch` 内部读 CR3 再决定写不写，
    // 那是唯一可靠的不变量（代价是每次换人多一条特权读，它在 P1 区间里，如实计入）。
    // 位置三条约束：①放掉 RUNQ 之后；②在 P1 的 `t0..d` 区间之内（§7.2：CR3 写是被测成本）；
    // ③在 `context_load` 之前，此后到换人只碰内核半区（所有 AS 共享，ADR-070 A1）⇒ 不会踩空。
    // **ADR-346 WP-1a**：FPU/SSE/AVX 上下文的立即保存（eager）。
    //
    // 为什么在**这里**（放掉 RUNQ 之后、`aspace_switch` 之前）：
    //   ① `XSAVE`/`XRSTOR` 会写内存，不能在持 RUNQ 的时候做；
    //   ② 它在 `aspace_switch` 之前 —— XSAVE 区经 HHDM 访问，与 CR3 无关；
    //   ③ 只对**用户任务**做：内核任务不碰 FPU（`user == false` 时 `xsave_pa == 0`）。
    //
    // **ADR-346 约束 3（两条入口）在本仓库是同一条**：
    //
    // `syscall_entry`（`trap.rs:1720`）最后也 `call aurora_trap_entry`，
    // 而 `aurora_trap_entry` 出口必经 `preempt_point`；`int 0xF0` 的 `yield_now` 同理。
    // 所以**这里就是唯一的换人点** —— 不存在「另一条路径漏掉」的可能。
    //
    // 如实记：ADR-346 写这条约束时假设有两条独立的换人入口。**本仓库不是那个形状**，
    // 两档入口在 Rust 侧合并成同一个函数。这条约束在这里自动满足，
    // 但「满足」是因为「只有一条路」。
    //
    // 仍然只对**用户任务**做：内核任务不碰 FPU（`user == false` 时 `xsave_pa == 0`）。
    if crate::arch::x86_64::fpu::available() {
        // 换出前：若 prev 是用户任务且有区 ⇒ 保存。
        let (prev_pa, prev_pages, prev_user) = prev_xsave;
        if prev_user && prev_pa != 0 {
            crate::arch::x86_64::fpu::save(crate::arch::x86_64::fpu::XsaveArea {
                pa: prev_pa,
                pages: prev_pages as usize,
            });
        }
        // 换入前：若 next 是用户任务且有区 ⇒ 恢复。
        let (next_pa, next_pages, next_user) = next_xsave;
        if next_user && next_pa != 0 {
            crate::arch::x86_64::fpu::restore(crate::arch::x86_64::fpu::XsaveArea {
                pa: next_pa,
                pages: next_pages as usize,
            });
        }
    }
    let target = if next_as == 0 { mm::our_cr3() } else { next_as };
    // SAFETY: target 来自登记时核对过的 AS 表项或内核根；内核半区等价由 aspace_new 保证；
    // 槽号与根表来自同一格的同一次读，所以位图写的是"这个表所属的 AS"
    let next_as_slot = if next_slot == NO_ASPACE { None } else { Some(next_slot) };
    unsafe { mm::aspace_switch(target, cpu, next_as_slot) };
    // ADR-893 S2.5b：装换入任务的 FS 基址（仅 dynlink；内核任务 0，清掉换出用户的 TLS）。
    #[cfg(feature = "dynlink")]
    crate::arch::x86_64::cpu::wrmsr(crate::arch::x86_64::cpu::MSR_FS_BASE, next_fs);
    #[cfg(not(feature = "dynlink"))]
    let _ = next_fs;
    // 换出去的那次中断不会经过异常桩出口，所以在这里替它记账（见 trap::p3_record_irq）
    trap::p3_record_irq(cpu, crate::tsc::now().wrapping_sub(trap::entry_tsc_of(cpu)));
    FLAGS[cpu].switches.fetch_add(1, Ordering::Relaxed);
    #[cfg(feature = "trace-switch")]
    {
        let mut s = rq(cpu);
        // 序号取"本次是第几次切换"：上面已经 `fetch_add(1)`，所以减 1。
        // **先取出来再格式化**——同一行里既加又读是两个时刻，日志会自相矛盾。
        let sw = FLAGS[cpu].switches.load(Ordering::Relaxed) - 1;
        crate::log_info!(
            "sw#{} cpu{} {}->{} me_frame={:#x} next_frame={:#x} st=[{:?},{:?},{:?}] need_rs={} ticks={}",
            sw, cpu, me, next, frame, resume,
            s.tasks[0].state, s.tasks[1].state, s.tasks[2].state,
            FLAGS[cpu].need.load(Ordering::Relaxed), FLAGS[cpu].ticks.load(Ordering::Relaxed)
        );
    }
    // 量具自检（§12.4.1 规则 3）：带这个 feature 时，在**被测量的那段之内**加一件
    // 已知耗时的事，P1 必须变大，否则"切换成本"这条基线是修辞。
    // 位置是要害：第一次这段写在下面的记账之后，bench 当场报"切换 min 625 -> 810 不符合"
    // —— 那条"不符合"报得对，因为注入根本没落进 `t0..d` 这个区间里。
    // 负载量级也是实测定下来的：单加一条 invlpg（几百周期）会被同构建两次 min 之差吞掉。
    #[cfg(feature = "bench-switch-load")]
    {
        unsafe { p1_extra_flush(frame) };
        crate::tsc::spin(20_000);
    }
    let d = crate::tsc::now() - t0;
    P1_LAST[cpu].store(d, Ordering::Relaxed);
    P1_SUM[cpu].fetch_add(d, Ordering::Relaxed);
    P1_MIN[cpu].fetch_min(d, Ordering::Relaxed);
    P1_MAX[cpu].fetch_max(d, Ordering::Relaxed);
    FLAGS[cpu].need.store(false, Ordering::Relaxed);
    // ADR-021：换入的人带的 IF 由**本 CPU 的窗口状态**决定，不由它自己的异常帧决定。
    // 两个计数都要报：只有 open 没有 closed 就等于从没测过"窗口关着时换入不能带 IF"。
    //
    // `fault-if-carriage` 是这条决定的负样本：它改回"任务自己带 IF"（硬件的默认行为），
    // 用来证明这条规则不是修辞——去掉它，M3a 记录过的故障形状必须回来。
    #[cfg(not(feature = "fault-if-carriage"))]
    let mut if_open = crate::arch::x86_64::apic::interrupts_enabled(cpu);
    #[cfg(feature = "fault-if-carriage")]
    let if_open = frame_if_bit(next).unwrap_or(false);
    // **换入用户任务时强制开窗**（#51 实测的修法）。ADR-021 的规矩是"IF 由本 CPU 的窗口
    // 决定"，那对**内核**任务成立：它们被换下时留下的是中断帧，恢复时 `iretq` 会把 IF 装回来。
    // **用户任务没有这个过程**：抢占发生在中断门里（硬件已清 IF），而换进 ring3 之后既没有人
    // 再 `iretq`、用户态也没有开中断的手段 ⇒ 它带着 IF=0 自旋到永远，整机停摆。
    // 现场：`framebuffer` 单档 5/5 停在 `init-user:` 之后，QMP 抓到的就是
    // `CPL=3 RIP=0x100000492（用户半区自旋）RFL=0x46 ⇒ IF=0 HLT=0`（BACKLOG §257）。
    // **ADR-021 的补全（2026-11-21 §481）**：除了用户任务，**首次运行的内核任务**也必须开窗。
    //
    // 上面那段论证的前提是「被换下时留下的是中断帧，恢复时 `iretq` 会把 IF 装回来」——
    // 那个前提**只对被抢占过的任务成立**。`spawn` 合成的那份帧（`frame[20] = 0x2`，IF=0）
    // 是它的**第一次**运行，没有「装回来」这一步。
    //
    // 后果（实测，QMP 抓到）：`q2_worker` 首次运行就 `IF=0` 自旋等 `Q2_ARMED`，
    // 而 tick 只在 IF=1 时被取走 ⇒ `FLAGS[cpu].need` 永远不置位 ⇒ `preempt_point`
    // 永远不换人 ⇒ 等门的任务永远等下去。整机停摆，表现是 120 s HANG。
    //
    // 判据：`RIP=q2_worker+0x55`（读 `Q2_ARMED` 的自旋）、`RFL=0x83`（IF=0）、`CPL=0`。
    // 频率：单跑 4/6 或 2/5，历史整链 3–6%。
    //
    // 为什么不用「frame 是不是合成的那一个」判断：`frame` 会在首次保存时被改写，
    // 而改写与「这一跑是不是第一次」之间没有原子性。用一个显式标记更可靠。
    // `fault-if-carriage` 负样本**必须把两条保护一起关掉**才能证明规则不是修辞：
    // 只关 ADR-021 那条（`if_open = frame_if_bit(next)`）而留下 `never_ran`，
    // 首次运行仍然会被开窗 ⇒ 负样本静默失效。实测（§481）：那次整链里
    // `IF 归任务就挂死` 从 HANG 变成了 PASS(33) —— 负样本失去了触发条件。
    //
    // 这不是「负样本坏了」，而是**它证的东西变了**：它原来证「窗口规则必要」，
    // 现在只证「`never_ran` 分支也能救」。两条都关掉，才回到原来证的那一条。
    #[cfg(not(feature = "fault-if-carriage"))]
    if force_if_open {
        if_open = true;
    }
    #[cfg(feature = "fault-if-carriage")]
    let _ = force_if_open;
    IF_LOADS[usize::from(if_open)].fetch_add(1, Ordering::Relaxed);
    // §220 **零串口换入探针**：run-701 实测 BSP 在 ring3 关中断自旋（IF=0 HLT=0 RIP 用户半区、
    // LAPIC IRR=32 已锁存）⇒ 要回答"换入它时牌是几"。只写静态量、串口零加行。
    // 槽0=最后一次 if_open 1=最后一次换入 gidx 2=最后一次 cpu 3=牌0换入次数 4=换入总次数
    // 槽5=**最后一次牌0换入的 gidx** 6=**那次的 cpu** 7=**它是第几次牌0换入**（§225）
    SWITCH_PROBE[0].store(u64::from(if_open), Ordering::Relaxed);
    SWITCH_PROBE[1].store(next as u64, Ordering::Relaxed);
    SWITCH_PROBE[2].store(cpu as u64, Ordering::Relaxed);
    if !if_open {
        // §225：只记"最后一次换入"抓不到目标那一刻（run-782 的最后一次是 AP 且 if_open=1）。
        // 这三槽专门锁存**最后一次牌=0 的换入**：5=gidx 6=cpu 7=它是第几次牌0换入。
        let n0 = SWITCH_PROBE[3].fetch_add(1, Ordering::Relaxed) + 1;
        SWITCH_PROBE[5].store(next as u64, Ordering::Relaxed);
        SWITCH_PROBE[6].store(cpu as u64, Ordering::Relaxed);
        SWITCH_PROBE[7].store(n0, Ordering::Relaxed);
    }
    SWITCH_PROBE[4].fetch_add(1, Ordering::Relaxed);
    // P1 的 SUM/MIN/MAX 三张表**今天仍是全局一份**。这在本段是成立的，因为
    // `runs_sched` 只有 BSP 为真——AP 跑调度之后，"两个核的切换成本"会被合成一个 min，
    // 那把尺子的含义就变了（与 P3/P5 同一件事，一起 per-CPU 化，见任务 #11 的第 2 步）。
    // SAFETY: resume 由 spawn 合成或上一次抢占时保存，落在该任务自己的栈上
    unsafe { context_load(resume, if_open as u64) }
}


/// ADR-040：把调度器实现装进 arch 的回调表。只在 after_switch 开头调用一次。
pub fn install_arch_hooks() {
    crate::hooks::install(crate::hooks::SchedHooks {
        mark_tick,
        mark_need: mark_need_self,
        current_id_snapshot: current_id_no_lock,
        init_idle_task,
        spawn,
        spawn_resident,
        bump_current_work,
        syscall_dispatch: crate::user::syscall_dispatch,
        park_current: crate::user::park_current,
        current_id,
        exit_current,
        exit_park: crate::user::exit_park,
        preempt_point: preempt_hook,
        // ADR-067/P5：#PF 修复接缝装的是 mm 的实现（sched 只是安装方，不加自己的逻辑）。
        demand_zero: mm::demand_zero_try,
        cow: mm::cow_try,
        deliver_signal: |f| { crate::user::deliver(f); },
    });
}

/// AP 工人经 hook 调用：只数自己的圈，不再直接碰 WORK。
pub fn bump_current_work() {
    WORK[current_id()].fetch_add(1, Ordering::Relaxed);
}

/// hook 的安全垫片：把“必须持有当前异常帧”的契约收在这里，表里只放安全 fn。
fn preempt_hook(frame: u64, cpu: usize) {
    // SAFETY: 调用点是异常出口，frame 指向本 CPU 刚保存的 TrapFrame；
    // 契约与 sched::preempt_point 的 SAFETY 注释相同。
    unsafe { preempt_point(frame, cpu) }
}

// ---------------------------------------------------------------- 同层成员
//
// `proc` / `user` / `elf` 与 `sched` 同级：四者都在回答同两件事——
// 谁在跑（`sched`/`proc`）、它手里的地址空间长什么样（`user`/`elf`）。
pub(crate) mod elf;
pub(crate) mod proc;
pub(crate) mod signal;
pub(crate) mod coredump;
pub(crate) mod sigabi;
pub(crate) mod corefmt;
pub(crate) mod sigdefault;
pub(crate) mod user;
#[cfg(all(feature = "aurorafs-store", feature = "blockdev"))]
pub(crate) mod store_abi;

// ---------------------------------------------------------------- ADR-204：下半部的真实消费者

/// **处理下半部队列**（ADR-204）。
///
/// ## 为什么放在 `idle_entry`
///
/// 需要「一个在安全上下文里、能反复跑、不占调度配额」的地方。`idle_entry` 正是：
/// 它只在没有别的可运行任务时被选中，而且循环里本来就有「转一圈再查」的节奏
/// （`task_wake_tick` 那段注释记的就是这个形状）。
///
/// ## 三条纪律（都来自 `idle_entry` 现有的注释）
///
/// 1. **有界**：一次最多处理 `MAX_BOTTOM` 条，不无限循环 —— 否则 idle 会饿死调度。
/// 2. **不阻塞**：不等待、不睡眠、不取可能被别人长期持有的锁。
/// 3. **不分配**：故障路径不分配（AGENTS.md 硬约束 6），而这里连正常路径也不分配。
///
/// ## 返回值
///
/// 返回处理了几条。调用方用它决定「要不要立刻再转一圈」——
/// 有活干时不该 `hlt`（那是下一次中断才醒）。
pub fn drain_bottom() -> usize {
    let mut items = [crate::time::timer::BottomItem {
        kind: crate::time::timer::Kind::Generic,
        token: 0,
    }; crate::time::timer::MAX_BOTTOM];
    let n = crate::time::timer::drain(&mut items);
    if n == 0 {
        return 0;
    }
    let mut handled = 0usize;
    for i in 0..n {
        if crate::network::socket::dispatch_timer(items[i].kind, items[i].token) {
            handled += 1;
        }
    }
    handled
}

/// 累计处理过的下半部条数（判据用）。
pub fn bottom_handled() -> u64 {
    BOTTOM_HANDLED.load(Ordering::Relaxed)
}

static BOTTOM_HANDLED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
