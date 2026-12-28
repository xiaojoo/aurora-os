//! `IrqSpinLock`（手册 §7.1，V1.2 R16 的五条修改全部落在这里）。
//!
//! M3a 时这里只能测**重入检测与锁序**，因为系统里只有一个运行中的核（AP 停在 bootloader
//! 的停车点上，ADR-014/019）。M3b 放 AP 之后，本文件有三条**因为多核才暴露出来**的错，
//! 都已经在下面这些代码里改掉，每条都对应一次真实的红：
//! * 预读说空闲、CAS 却失败 ⇒ 旧实现当"状态被写坏"当场 L4。多核下这是一次正常竞争。
//! * 等级栈 `INNERMOST` 是一份全局值 ⇒ 两个 CPU 交错取锁会互相伪造"外层等级"，
//!   报出根本不存在的嵌套。现在按 CPU 槽位各存一份。
//! * 等锁上界是"自旋 2^32 次" ⇒ 那不是看门狗。现在按时间界判，并把等待本身记成数字。
//!
//! 还有两条今天**仍然**测不到，不要写成已验证：
//! * `Mapping::drop` 依赖的 TLB shootdown（§6.6）还没实现，所以"持锁期间另一个 CPU
//!   还在用旧 TLB 条目"这条路没被测过；
//! * 中断上下文里取锁的禁令只有堆这一把有守卫（`heap::refuse_if_isr`），其它锁没有。
//!
//! 四个设计点：
//! 1. **持有者令牌是本 CPU 的 LAPIC id**（理由写在 `cpu_token` 上：用栈帧地址判不出
//!    "同一 CPU 的第二个栈帧重入同一把锁"，那种自死锁只会退化成关中断自旋）。
//!    多核下它顺带解决了另一个问题：两个 CPU 不可能撞出同一个令牌，前提是
//!    `cpu::reserve_ap_slot` 拒绝重复 id——那条检查不是洁癖，是这条判据的地基。
//! 2. **`lockdep` 只在 CAS 成功之后记录**。§7.1 R16 的原文理由：在抢占成功之前记录，
//!    失败的那次获取也会污染依赖图 ⇒ 假阳性 ⇒  eventually 有人把 lockdep 关掉。
//! 3. **守卫 `#[must_use]`**：丢弃它等于立刻释放，锁就白拿了。
//! 4. **不做 Relaxed 预读**：多核下预读的结果在 CAS 时一律可能已经失效，留着只会诱导
//!    "预读说空闲就可以直接写"这种错误分支——旧实现就是这么写出那条假的 L4 的。

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};

use crate::instructions;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LockRank(pub u8);

impl LockRank {
    /// **锁名（只用于诊断）**（ADR-222）。
    ///
    /// 锁序违规的日志原来只说 `外层 rank=37 本次 rank=6` ——
    /// **37 是哪把锁、6 是哪把锁，得靠人肉去数**。
    /// 实测为此浪费了一整轮（先是怀疑 `QUEUE_LOCK`，最后才发现是 AHCI 的 `XFER`）。
    ///
    /// 这个函数只读常量、不进临界区、不分配，可以安全地在崩溃路径调用。
    pub const fn name(self) -> &'static str {
        match self.0 {
            1 => "BLK_DRV",
            2 => "FS_TXN",
            3 => "TEST_MOD",
            4 => "GROW",
            5 => "WAITQ",
            6 => "TIMER",
            8 => "RUNQ",
            10 => "HEAP",
            20 => "VMM",
            30 => "PMM",
            34 => "HANDLE_TABLE",
            35 => "HANDLE",
            36 => "NET",
            37 => "BLOCK",
            38 => "DENTRY",
            39 => "NOTIFY",
            40 => "LEDGER",
            41 => "RAND",
            42 => "FW",
            43 => "NET_RX",
            45 => "DRV_TABLE",
            50 => "ACPI",
            60 => "TEST",
            70 => "IRQ",
            _ => "?",
        }
    }
}


/// 等级就是"从外到内的获取顺序"，数值小的先拿、嵌套时必须严格递增。
/// 今天真实的嵌套链只有一条，所以这张表的次序不是排版而是调用关系：
/// `堆(10) -> VMM(20) -> PMM(30) -> 台账(40)`；ACPI(50) 目前只在启动期单独用。
/// 新增一把锁必须先改 `docs/architecture/lock-order.md`（§7.1 的原文要求）。
/// 等级 1：块异步驱动门闩；必须先于驱动锁与块队列锁（ADR-259）。
pub const RANK_BLOCK_DRIVER: LockRank = LockRank(1);
/// 等级 2：AuroraFS COW 写事务互斥锁（`filesystem/aurorafs.rs` 的 `TXN_LOCK`，ADR-885）。
/// 高于块驱动门闩 `RANK_BLOCK_DRIVER(1)`、严格低于 AHCI 外层限制 `rank < 4`（ADR-248），
/// 且 `< 6` 允许持锁开中断等待块完成。串行化 `read_transaction → execute → publish` 与提交快照缓冲。
pub const RANK_FS_TXN: LockRank = LockRank(2);
/// 等级 4：堆增长锁（ADR-081 决策 4）。**必须低于 TIMER(6)**，这不是排版而是死锁条件：
/// 增长要调 `mm::map`(VMM20)，而等 VMM 时若持着 rank>=6 的锁就不能开窗（开窗会让 tick 取
/// TIMER(6) 撞锁序），于是取不到 shootdown IPI ⇒ 请求方超时升 L4（BACKLOG §204 的根因）。
/// 持 GROW(4) 等 VMM 时 `INNERMOST=4 < 6` ⇒ 满足 ADR-081 决策 1 的条件 2 ⇒ 可以开窗。
/// 取锁顺序：GROW(4) → HEAP(10) 读快照 → 放 HEAP → 只持 GROW 调 mm::map → 再取 HEAP 提交。
pub const RANK_GROW: LockRank = LockRank(4);
pub const RANK_HEAP: LockRank = LockRank(10);
/// 每 CPU 运行队列的所有权（ADR-047 决策 2，`sched::RQ`）。
///
/// 为什么是 8 而不是 9 或 12：`INNERMOST` 用 0 表示"没持锁"（`prev_rank != 0` 那道判据），
/// 所以比堆更外层的锁只有 1..9 这九格可取；`spawn` 在队列锁内要任务栈 ⇒ 必须能向下嵌套
/// `HEAP(10)`，因此 8 < 10；留 9 是给"将来仍在堆之下、但在队列之外"的锁。
/// 允许的内部嵌套见 `docs/architecture/lock-order.md`：**不许**跨 `context_load` 持有，
/// 也不许在锁内 drop `Mapping`（那会等 shootdown 回执 = 等别的 CPU 开中断）。
pub const RANK_RUNQ: LockRank = LockRank(8);
pub const RANK_VMM: LockRank = LockRank(20);
pub const RANK_PMM: LockRank = LockRank(30);
/// 句柄表指针数组与私有表生命周期（`capability/handle.rs`，ADR-766）。
///
/// 只保护 `PROC_TABLES` 指针数组、全局聚合读数、释放与跨表迁移；普通句柄操作只取
/// 所在表的 `RANK_HANDLE(35)`。合法嵌套是 34 → 35；锁内不分配/不归还页框。
pub const RANK_HANDLE_TABLE: LockRank = LockRank(34);
/// ADR-892：动态挂载表（`filesystem/fs_open.rs` 的 `DYN`）。**叶子锁**：临界区只读/写
/// 定长表项与开计数，不取任何别的锁、不探盘、不让出。与 HANDLE(35) **从不嵌套**——
/// open 计数在 HANDLE 锁外顺序取 33；umount 持 33 读原子计数。rank 33 空闲（34 已占）。
pub const RANK_MOUNT_TABLE: LockRank = LockRank(33);
/// 用户句柄表（P7）。只读文件对象**不持有页框** ⇒ 表锁内只许调台账(40)、不许调 mm(20)；
/// 盘 I/O 也不在锁内（AHCI 在关中断下只能走轮询宽限窗）。见 `docs/architecture/lock-order.md`。
pub const RANK_HANDLE: LockRank = LockRank(35);

/// 等级 36：socket 表（`network::socket::TABLE`，ADR-181）。
///
/// **为什么紧贴 35 之后**：socket 表只被 `handle` 层的 socket 句柄操作调用，
/// 那些路径已经持 `RANK_HANDLE(35)` ⇒ 本锁必须**比 35 深**才满足严格递增。
/// 而它内部不取任何锁（队列操作全在本表锁内完成），所以 36 是安全的下界。
///
/// **它不在中断上下文取**：收包路径（`socket::enqueue`）今天只从
/// 用户态 syscall 侧调，不从中断里调 —— 若将来接到真收包中断，
/// 这一行要改成 `true` 并重跑 ADR-081 决策 2 的判据。
pub const RANK_NET: LockRank = LockRank(36);
/// 块设备传输（`driver/ahci.rs` 的 `XFER`，ADR-190）。
///
/// **为什么必须比 `RANK_HANDLE(35)` 深**：句柄层在锁外做磁盘 IO（取票/提交两段），
/// 所以它调用传输时**不持** HANDLE；但传输本身要防「两个调用方同时用同一块
/// DMA 缓冲」。
///
/// **为什么不能复用 `RANK_NET(36)`**：那是 socket 表的锁，与块设备无关，
/// 合用会让「socket 里读盘」变成同等级重入。
pub const RANK_BLOCK: LockRank = LockRank(37);
/// dentry 缓存（`filesystem/vfs_ro.rs` 的 `DENTRY_LOCK`，ADR-195）。
///
/// **叶子锁**：临界区里只读写缓存表本身，不取任何别的锁。
/// 比 `RANK_BLOCK(37)` 深：路径解析可能发生在持有块层锁的上下文里（虽然今天没有），
/// 而缓存命中时**不碰盘**，所以放在 38 是安全的。
pub const RANK_DENTRY: LockRank = LockRank(38);
/// 用户完成通知账本（`filesystem/block_notify.rs`，ADR-259）。叶子锁，只读写 Copy 记录。
pub const RANK_NOTIFY: LockRank = LockRank(39);
pub const RANK_LEDGER: LockRank = LockRank(40);
pub const RANK_RAND: LockRank = LockRank(41);
/// 等级 42：防火墙规则表（`network/fw.rs` 的 `FW`，ADR-267）。
///
/// **叶子**：临界区只执行已验证字节码（≤128 步纯计算）与读写定长状态，不取任何锁、不分配、不 yield。
/// 防火墙包原选 41，与已合入的 `RANK_RAND` 冲突，合入时顺延为 42（R29 已由使用者批准，见 ADR-267）。
/// **不在中断上下文取** ⇒ `IrqSpinLock::new`（lock-order.md 末列"否"）。
pub const RANK_FW: LockRank = LockRank(42);
/// 等级 43：virtio-net RX 已消费帧 FIFO 与消费进度（`driver/virtio.rs` 的 `RX_STATE`，ADR-765）。
///
/// 只在任务/下半部上下文取（`IrqSpinLock::new`，ISR 不取），临界区内只访问
/// `DriverCtx` 的 DMA/MMIO（取 `RANK_DRIVER_TABLE(45)`，43 < 45 合法），
/// 不调用 `deliver_frame`、socket 表（`RANK_NET(36)`）或防火墙（`RANK_FW(42)`）。
pub const RANK_NET_RX: LockRank = LockRank(43);
pub const RANK_ACPI: LockRank = LockRank(50);
/// 等级 45：**驱动资源表与驱动注册表**（`driver::TABLE` / `driver::REGISTRY`），ADR-760 第十八片。
///
/// 两张表都是**叶子**：锁内只读/写一格表项，不调任何会取别的锁的函数。
/// 所以同用一个等级是安全的——它们从不互相嵌套（`probe_device` 先把表项快照到栈上再出锁调 probe，
/// 见该文件；`alloc_mmio` 的 `MmioRegion::map` 也在取锁之前完成）。
///
/// 为什么 45：它要能被"已经持着块层/驱动锁"的路径调用。`RANK_BLOCK(37)`、`RANK_DENTRY(38)`、
/// `RANK_NOTIFY(39)` 都在它之上；而 `RANK_ACPI(50)` 是启动期一次性解析，不与它嵌套。
/// 若把它放在 37 以下，`ahci::transfer` 持 `RANK_BLOCK` 时调 `dma_write*` 就会当场报锁序违规。
pub const RANK_DRIVER_TABLE: LockRank = LockRank(45);
/// 跨核竞争用例专用（`smp::CONTENTION_LOCK`）。排在最内层是因为它**不嵌套任何东西**：
/// 临界区里只有一次原子读改写，不调分配器、不碰页表、不打日志。
/// 给它一个独立的等级而不是复用 40/50，是为了让"测试锁混进了真实嵌套链"这种错误
/// 当场报成锁序违规，而不是安静地共用一个数字。
pub const RANK_TEST: LockRank = LockRank(60);

/// 等级 70：**中断认领表**（`irq::TABLE`），ADR-760 第十七片。
///
/// 为什么它必须排在最内层（70 > TEST 的 60）而不是按"逻辑重要性"往前提：
/// `irq::dispatch` 在**中断上下文**里取这把锁，而中断可以打断任何持锁的任务。
/// 锁序判据是 `rank <= 外层 ⇒ 违规`，所以"ISR 里能取的锁"必须比任何可能在开中断
/// 状态下被持有的锁都大 —— 否则任务持 `RANK_BLOCK(37)` 时来一发中断，
/// dispatch 取它就会报 `外层 rank=37 本次 rank=X`。
///
/// 反过来，本锁的临界区只有"读一格表 / 写一格表"，不调用任何会取别的锁的函数，
/// 所以把它放在最深处不产生任何"持 70 去取别人"的路径。
///
/// 它用 `new_isr_taken`：ISR 里要取 ⇒ `never_taken_in_isr = false` ⇒ 自旋期间不开中断窗
/// （那条开窗的三个条件里第一个就不成立），这与 ADR-081 决策 1 一致。
pub const RANK_IRQ: LockRank = LockRank(70);

/// 等待的世代号（ADR-053 决策 3，P4a）。
///
/// 为什么放 `sync` 而不是 `sched`：`sched -> sync` 这条边已经存在，类型放这边不新增依赖；
/// 反过来放会让 `sync` 依赖 `sched`，把 `sched` 拉进环 A（SCC 闸与站点棘轮会同时红）。
/// `seq` 用来分辨"叫醒的是这次等待"，而不是上一次遗留的那次——陈旧 wake 必须无效。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitToken {
    /// 等待队列编号（P4b 的 `WaitQueue` 用它定位；P4a 的同核用例填 0）
    pub queue: u8,
    /// 本次等待的世代号，由等待方单调递增地取
    pub seq: u64,
}

/// 等待队列锁（ADR-047 决策 3 / ADR-053，P4b 落地）。
/// 等级 5：必须**低于**运行队列锁 `RANK_RUNQ(8)`，因为持等待队列锁时要叫醒别人（取 RUNQ）；
/// 又必须低于 `HEAP(10)`，方向才与"从外到内递增"一致。0 是"没持锁"的哨兵，不能当等级用。
/// 嵌套方向唯一：`WAITQ -> RUNQ`；反向在同 CPU 上由 `lock()` 的等级判据当场升 L4。
pub const RANK_WAITQ: LockRank = LockRank(5);
/// 定时器轮（P6/ADR-058）。等级 6：夹在 `WAITQ(5)` 与 `RUNQ(8)` 之间，因为两个方向都要嵌套它——
/// `wait_while` 持 WAITQ 注册到期项（5→6），tick 扫描持 TIMER 叫醒任务要取 RUNQ（6→8）。
/// 0 是"没持锁"哨兵、5/8 已占，1..9 里只剩 6/7/9 可用，取 6 给两侧都留了余地。
pub const RANK_TIMER: LockRank = LockRank(6);

/// 等待队列表（ADR-863）：队列槽覆盖 `u8` 编号域全部 256 个 ID，等待者槽不再按队列定长，
/// 而是**每任务一格**（任务全局下标 `me`），容量 = 启动期传入的任务槽上界（`sched::MAX_TASKS_TOTAL`）。
///
/// ## 为什么是「每任务一格」
///
/// 一个任务同一时刻至多阻塞在一个等待队列上（`wait_while` 阻塞前必先入队，被唤醒后先由
/// `remove_task` 摘链才返回），所以把等待者节点按任务下标索引既不会跨队列复用冲突，也
/// 不需要全局空闲链表或额外的分配锁：第 `me` 格只属于第 `me` 个任务。两个任务在不同队列上
/// 同时阻塞时，各自只碰自己的 u64 字，字段用原子量避免形成共享 `&mut` 别名（跨队列锁也
/// 不会互相踩）。队列锁 `RANK_WAITQ(5)` 仍保护本队列的链表头与计数；任务格的生命周期与队列锁
/// 同步：入队写格、唤醒/摘链清格都在持有该队列锁时完成。
///
/// 队列槽与等待者字都放在启动期 `dyntable::BootTable` 的同一段连续页里：
/// 前段是 `2 * cap` 个 `AtomicU64`（每任务 2 字：seq 与 meta），后段是 `256` 个
/// `WaitQueue`（`BootSlice<WaitQueue>` 存进 `Once`，发布后只读共享）。定长常量
/// `MAX_WAIT_QUEUES` / `MAX_WAITERS` 随之删除（ADR-863）。
///
/// 等待的失败分类（B 类资源 / C 类契约）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitError {
    /// 槽满：调用方**不得**阻塞，应改用轮询或退避
    NoCapacity,
    /// 回调表还没装（启动早期）或当前上下文不是任务：调用方不得阻塞
    NotInstalled,
    /// ADR-872：被未屏蔽的待处理信号打断，调用方应返回 `EINTR`。
    Interrupted,
}

/// 带时限等待的三种结局（ADR-058 决策 5 / ADR-872 新增加中断）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitOutcome {
    /// 条件成立（可能是入队前就成立，也可能是被条件唤醒）
    Condition,
    /// 到期被定时器叫醒，而条件仍不成立
    TimedOut,
    /// ADR-872：被未屏蔽的待处理信号打断（条件仍不成立）。
    Interrupted,
}

/// 依赖反转表（ADR-053 决策 1）：`sync` 不引用 `sched`，否则会把 `sched` 拉进环 A。
/// 由 `sched::install_wait_ops()` 在启动期装一次，之后只读；默认桩让装表前的调用安全失败。
pub struct WaitOps {
    /// 当前任务的全局下标；`usize::MAX` = 当前上下文不是任务
    pub current: fn() -> usize,
    /// 把该任务标成 `Blocked(token)`（内部自己取 RUNQ 锁）
    pub block: fn(usize, WaitToken) -> bool,
    /// 世代号匹配时把 `Blocked` 转回 `Runnable` 并立目标 CPU 的 need 牌
    pub wake: fn(usize, WaitToken) -> bool,
    /// 让出（自陷 resched，ADR-049）。**必须在放掉 WAITQ 锁之后调用**
    pub yield_now: fn(),
    /// 给该任务注册一个到期项（P6b）。**在持 WAITQ 时被调用** ⇒ 内部取 TIMER(6)，
    /// 方向 5→6 合法（lock-order.md）。槽满回 false，调用方不得阻塞。
    pub timer_add: fn(usize, WaitToken, u64) -> bool,
    /// 取消该任务的到期项；返回 true 表示它当时还挂着（即不是定时器叫醒的）。
    pub timer_del: fn(usize, WaitToken) -> bool,
    /// ADR-872：该任务是否有未屏蔽的待处理信号（只读，不消费 pending）。
    pub interrupted: fn(usize) -> bool,
}

fn no_current() -> usize { usize::MAX }
fn no_block(_: usize, _: WaitToken) -> bool { false }
fn no_wake(_: usize, _: WaitToken) -> bool { false }
fn no_yield() {}
fn no_timer_add(_: usize, _: WaitToken, _: u64) -> bool { false }
fn no_timer_del(_: usize, _: WaitToken) -> bool { false }
fn no_interrupted(_: usize) -> bool { false }

/// 安装之前读到的就是这一份：每个函数都"什么也不做 / 报失败"。
/// 与安装后的表**同型**，所以调用点不需要分支 —— 这正是原来 `OpsCell` 初值的语义，
/// 换 `Once` 之后原样保留，行为一格没动。
static DEFAULT_WAIT_OPS: WaitOps = WaitOps {
    current: no_current, block: no_block, wake: no_wake, yield_now: no_yield,
    timer_add: no_timer_add, timer_del: no_timer_del, interrupted: no_interrupted,
};

/// `WaitOps` 七个字段全是函数指针（`Copy`），所以 `Send + Sync` 直接成立。
///
/// **ADR-760 第三十七片**：原来是 `OpsCell(UnsafeCell<WaitOps>)` + `unsafe impl Sync`
/// + 两处 `unsafe { &* / &mut * }`，共 3 处。它和 `bus/pci` 的 ECAM、`bus/acpi` 的摘要
/// 是同一形态（启动期写一次、之后只读），那两处早在第六片就迁到 `Once<T>` 了，
/// 这一张表是**漏掉的**。
static WAIT_OPS: crate::once::Once<WaitOps> = crate::once::Once::new();

/// 启动期安装一次（由 sched 调）。
pub fn install_wait_ops(o: WaitOps) {
    if WAIT_OPS.init(o).is_err() {
        // 重复安装说明启动编排变了。原来会静默覆盖，现在变成显式报错 ——
        // 与 `mp_store` 那次同一条理由：这类事实值得看见。
        crate::log_fatal!("wait ops 被装了第二次");
    }
}

fn wait_ops() -> &'static WaitOps {
    WAIT_OPS.get().unwrap_or(&DEFAULT_WAIT_OPS)
}

const NO_NEXT: u16 = u16::MAX;

/// 队列槽数：`wait_queue(id: u8)` 的编号域就是 0..=255，不再拍一个更小的 `MAX_WAIT_QUEUES`。
const WAIT_QUEUE_SLOTS: usize = 1 << 8;

/// 每任务等待格占两个 `AtomicU64`：字 0 = `seq`，字 1 = `queue(u8) | next(u16)<<8 | used<<24`。
const WAITER_WORDS_PER_SLOT: usize = 2;
const SLOT_QUEUE_MASK: u64 = 0xff;
const SLOT_NEXT_SHIFT: u32 = 8;
const SLOT_NEXT_MASK: u64 = 0xffff << SLOT_NEXT_SHIFT;
const SLOT_USED_BIT: u64 = 1 << 24;

fn slot_meta(queue: u8, next: u16, used: bool) -> u64 {
    (queue as u64) | ((next as u64) << SLOT_NEXT_SHIFT) | if used { SLOT_USED_BIT } else { 0 }
}

fn slot_decode(meta: u64) -> (u8, u16, bool) {
    ((meta & SLOT_QUEUE_MASK) as u8,
     ((meta & SLOT_NEXT_MASK) >> SLOT_NEXT_SHIFT) as u16,
     (meta & SLOT_USED_BIT) != 0)
}

/// 锁保护的本队列状态：链表头（任务槽下标）、世代号与计数。等待者节点本体在全局字区里。
struct WaitInner {
    head: u16,
    seq: u64,
    blocks: u64,
    wakes: u64,
    /// 队列空时还来叫的次数：它是"生产者跑在消费者阻塞之前"的合法情形，
    /// 也是丢唤醒变异要盯的数之一（配合 blocks/wakes 一起看才有意义）。
    empty_wakes: u64,
    /// 链上仍在等待的任务数（与 `stats` 的第 4 项一致；不再扫描整个槽数组）。
    waiting: usize,
}

/// 一把等待队列。锁与队列状态同体，`RANK_WAITQ`；等待者节点在启动期动态字区里。
pub struct WaitQueue(IrqSpinLock<WaitInner>);

/// 队列槽与等待者字共享的启动期区域（`BootTable.adopt` 单次发布）。
static WAIT_STORAGE: crate::dyntable::BootTable = crate::dyntable::BootTable::empty();
/// 等待者槽容量（任务槽上界）；0 = 尚未初始化。
static WAITER_CAP: AtomicUsize = AtomicUsize::new(0);

struct WaitQueues {
    view: crate::dyntable::BootSlice<WaitQueue>,
}
/// 队列槽的只读共享视图：启动期写入 256 个 `WaitQueue::new()` 后发布，此后只读。
static WAIT_QUEUES: crate::once::Once<WaitQueues> = crate::once::Once::new();

fn waiter_words() -> &'static [AtomicU64] {
    let cap = WAITER_CAP.load(Ordering::Acquire);
    if cap == 0 {
        return &[];
    }
    let Some(words) = cap.checked_mul(WAITER_WORDS_PER_SLOT) else { return &[] };
    WAIT_STORAGE.u64s(0, words)
}

fn waiter_slot_index(task: usize) -> Option<usize> {
    let cap = WAITER_CAP.load(Ordering::Acquire);
    if cap == 0 || task >= cap || task > NO_NEXT as usize {
        return None;
    }
    Some(task)
}

fn slot_word_index(idx: usize) -> Option<usize> {
    idx.checked_mul(WAITER_WORDS_PER_SLOT)?.checked_add(1)
}

fn slot_meta_of(words: &[AtomicU64], idx: usize) -> Option<u64> {
    let at = slot_word_index(idx)?;
    words.get(at).map(|w| w.load(Ordering::Relaxed))
}

fn write_slot(words: &[AtomicU64], idx: usize, tok: WaitToken, next: u16) {
    let base = idx * WAITER_WORDS_PER_SLOT;
    if base + 1 >= words.len() {
        return;
    }
    words[base].store(tok.seq, Ordering::Relaxed);
    words[base + 1].store(slot_meta(tok.queue, next, true), Ordering::Relaxed);
}

fn clear_slot(words: &[AtomicU64], idx: usize) {
    let base = idx * WAITER_WORDS_PER_SLOT;
    if base + 1 < words.len() {
        words[base + 1].store(0, Ordering::Relaxed);
    }
}

/// 给定等待者容量的动态区字节数（队列槽 + 每任务两字）；`cap == 0` 或溢出返回 `None`。
pub fn wait_table_bytes(waiter_cap: usize) -> Option<usize> {
    if waiter_cap == 0 || waiter_cap > NO_NEXT as usize {
        return None;
    }
    let words = waiter_cap
        .checked_mul(WAITER_WORDS_PER_SLOT)?
        .checked_mul(core::mem::size_of::<AtomicU64>())?;
    let queues = WAIT_QUEUE_SLOTS
        .checked_mul(core::mem::size_of::<WaitQueue>())?;
    words.checked_add(queues)
}

/// 引导期初始化等待队列表（ADR-863）：清零并发布 `va` 起的连续页。
///
/// 只在 `main.rs::stage_memory`（尚无任务/中断读者）调用一次。`va` 区布局：
/// 前 `waiter_cap * 16` 字节为每任务两字的原子格，随后紧接 `256` 个 `WaitQueue`。
/// 参数非法、容量超 `u16` 槽号或重复初始化返回 `false` 且不改已有状态。
pub fn init_wait_tables(waiter_cap: usize, va: u64) -> bool {
    let Some(bytes) = wait_table_bytes(waiter_cap) else { return false; };
    if !WAIT_STORAGE.adopt(va, bytes) {
        return false;
    }
    let word_len = waiter_cap * WAITER_WORDS_PER_SLOT;
    if WAIT_STORAGE.u64s(0, word_len).len() != word_len {
        return false;
    }
    let queue_off = word_len * core::mem::size_of::<AtomicU64>();
    let mut view = WAIT_STORAGE.plain::<WaitQueue>(queue_off, WAIT_QUEUE_SLOTS);
    if view.len() != WAIT_QUEUE_SLOTS {
        return false;
    }
    for q in view.as_mut_slice() {
        *q = WaitQueue::new();
    }
    WAITER_CAP.store(waiter_cap, Ordering::Release);
    if WAIT_QUEUES.init(WaitQueues { view }).is_err() {
        WAITER_CAP.store(0, Ordering::Release);
        return false;
    }
    // 页大小固定 4 KiB；这里不引用 memory::PAGE（sync 不新增到 memory 的依赖边）。
    crate::log_info!(
        "wait: 动态表 队列={} 等待者槽={} 字节={} 页={} base={:#x}",
        WAIT_QUEUE_SLOTS, waiter_cap, bytes, bytes.div_ceil(4096), va
    );
    true
}

impl WaitQueue {
    pub const fn new() -> Self {
        WaitQueue(IrqSpinLock::new_isr_taken(RANK_WAITQ, WaitInner {
            head: NO_NEXT,
            seq: 0,
            blocks: 0,
            wakes: 0,
            empty_wakes: 0,
            waiting: 0,
        }))
    }

    /// 条件等待（ADR-053 决策 2）：**查条件与入队在同一把锁内**，放锁后才切走。
    ///
    /// 为什么这样就不丢唤醒：致命窗口是"查完条件到入队之间插进一次 wake"，
    /// 而这两步同锁，插不进来。放锁之后即使立刻被 wake，本任务已是 `Runnable`，
    /// 让出后仍会被选回来。反过来，**持锁切走**会让守卫在阻塞期间一直不释放
    /// （`IrqGuard` 的 Drop 在函数返回时执行，而阻塞者不返回），唤醒方全死。
    ///
    /// `cond` 必须是**廉价谓词**：它在锁内被调用，不得睡眠、不得取比 WAITQ 更外层的锁。
    /// 返回 `Ok(true)` = 条件成立（可能没阻塞，也可能被唤醒后成立）。
    /// ADR-872：条件仍不成立且存在未屏蔽的待处理信号时返回 `Err(Interrupted)`；
    /// 条件成立优先于中断（先判 `cond()`，再判 `interrupted`）。
    pub fn wait_while(&self, qid: u8, cond: impl Fn() -> bool) -> Result<bool, WaitError> {
        let o = wait_ops();
        let me = (o.current)();
        if me == usize::MAX {
            return Err(WaitError::NotInstalled);
        }
        let enqueued = {
            let mut g = self.0.lock();
            let inner = g.get();
            if cond() {
                return Ok(true); // 条件已成立：不入队，也不阻塞
            }
            let Some(idx) = waiter_slot_index(me) else {
                return Err(WaitError::NoCapacity);
            };
            let words = waiter_words();
            let Some(meta) = slot_meta_of(words, idx) else {
                return Err(WaitError::NoCapacity);
            };
            if (meta & SLOT_USED_BIT) != 0 {
                return Err(WaitError::NoCapacity);
            }
            inner.seq = inner.seq.wrapping_add(1);
            let tok = WaitToken { queue: qid, seq: inner.seq };
            if !(o.block)(me, tok) {
                return Err(if (o.interrupted)(me) {
                    WaitError::Interrupted
                } else {
                    WaitError::NotInstalled
                });
            }
            write_slot(words, idx, tok, inner.head);
            inner.head = idx as u16;
            inner.waiting += 1;
            inner.blocks += 1;
            true
        }; // ← 锁在这里放掉，**然后**才切走
        if enqueued {
            (o.yield_now)();
            // 回来就摘链：正常路径下 wake 已经摘过，这里兜住"被直接 wake_task 叫醒"的情形
            let _ = self.remove_task(me);
        }
        if cond() {
            return Ok(true);
        }
        if (o.interrupted)(me) {
            return Err(WaitError::Interrupted);
        }
        Ok(false)
    }

    /// 带时限的条件等待（P6b，形状由 ADR-058 决策 5/6 定死）。
    ///
    /// 与 `wait_while` 同一套防丢唤醒协议（查条件与入队同锁、**放锁后**才切走），
    /// 另加一个到期项：**等待槽与轮项共用同一个 token**，所以条件唤醒与到期唤醒谁先都能被
    /// `wake_task` 认；后到者看到状态已不是 `Blocked`，返回 false，无副作用。
    /// 持 WAITQ(5) 调 `timer_add` 取 TIMER(6)，方向合法。
    /// 醒来后先摘两处注册，再按 `cond()` 与 `interrupted()` 分结局：
    /// 条件真 ⇒ Condition；条件假且被未屏蔽信号打断 ⇒ Interrupted；否则假 ⇒ TimedOut。
    /// 优先级固定为 Condition > Interrupted > TimedOut。
    pub fn wait_while_until(
        &self,
        qid: u8,
        cond: impl Fn() -> bool,
        deadline: u64,
    ) -> Result<WaitOutcome, WaitError> {
        let o = wait_ops();
        let me = (o.current)();
        if me == usize::MAX {
            return Err(WaitError::NotInstalled);
        }
        let tok = {
            let mut g = self.0.lock();
            let inner = g.get();
            if cond() {
                return Ok(WaitOutcome::Condition);
            }
            let Some(idx) = waiter_slot_index(me) else {
                return Err(WaitError::NoCapacity);
            };
            let words = waiter_words();
            let Some(meta) = slot_meta_of(words, idx) else {
                return Err(WaitError::NoCapacity);
            };
            if (meta & SLOT_USED_BIT) != 0 {
                return Err(WaitError::NoCapacity);
            }
            inner.seq = inner.seq.wrapping_add(1);
            let tok = WaitToken { queue: qid, seq: inner.seq };
            if !(o.block)(me, tok) {
                if (o.interrupted)(me) {
                    return Ok(WaitOutcome::Interrupted);
                }
                return Err(WaitError::NotInstalled);
            }
            if !(o.timer_add)(me, tok, deadline) {
                // 注册不成：状态已经标了 Blocked，必须自己改回去，否则永久阻塞
                let _ = (o.wake)(me, tok);
                return Err(WaitError::NoCapacity);
            }
            write_slot(words, idx, tok, inner.head);
            inner.head = idx as u16;
            inner.waiting += 1;
            inner.blocks += 1;
            tok
        }; // ← 两把锁都放掉，然后才切走
        (o.yield_now)();
        let _ = self.remove_task(me);
        // 条件先叫醒时必须取消轮项，否则它占着槽一直到 deadline（判据会数残留）
        let _ = (o.timer_del)(me, tok);
        if cond() {
            return Ok(WaitOutcome::Condition);
        }
        if (o.interrupted)(me) {
            return Ok(WaitOutcome::Interrupted);
        }
        Ok(WaitOutcome::TimedOut)
    }

    /// 叫醒队首一个。返回实际转移的状态数（0 或 1）。
    pub fn wake_one(&self) -> usize {
        let o = wait_ops();
        let mut g = self.0.lock();
        let inner = g.get();
        if inner.head == NO_NEXT {
            inner.empty_wakes += 1;
            return 0;
        }
        let h = inner.head as usize;
        let words = waiter_words();
        let Some(meta) = slot_meta_of(words, h) else {
            inner.head = NO_NEXT;
            inner.waiting = 0;
            return 0;
        };
        let (queue, next, _used) = slot_decode(meta);
        let seq = words[h * WAITER_WORDS_PER_SLOT].load(Ordering::Relaxed);
        inner.head = next;
        inner.waiting = inner.waiting.saturating_sub(1);
        clear_slot(words, h);
        inner.wakes += 1;
        // 持 WAITQ 取 RUNQ：方向合法（5 -> 8），见 lock-order.md
        if (o.wake)(h, WaitToken { queue, seq }) { 1 } else { 0 }
    }

    /// 叫醒全部，返回实际转移数。
    pub fn wake_all(&self) -> usize {
        let o = wait_ops();
        let mut n = 0usize;
        let mut g = self.0.lock();
        let inner = g.get();
        let mut cur = inner.head;
        inner.head = NO_NEXT;
        inner.waiting = 0;
        let words = waiter_words();
        while cur != NO_NEXT {
            let i = cur as usize;
            let Some(meta) = slot_meta_of(words, i) else { break; };
            let (queue, next, _used) = slot_decode(meta);
            let seq = words[i * WAITER_WORDS_PER_SLOT].load(Ordering::Relaxed);
            cur = next;
            clear_slot(words, i);
            inner.wakes += 1;
            if (o.wake)(i, WaitToken { queue, seq }) {
                n += 1;
            }
        }
        n
    }

    /// 把某个任务从链上摘掉（杀死阻塞任务时用，ADR-053 决策 4）。
    pub fn remove_task(&self, task: usize) -> bool {
        let mut g = self.0.lock();
        let inner = g.get();
        if waiter_slot_index(task).is_none() {
            return false;
        }
        let target = task as u16;
        let words = waiter_words();
        let mut cur = inner.head;
        let mut prev = NO_NEXT;
        while cur != NO_NEXT {
            let i = cur as usize;
            let Some(meta) = slot_meta_of(words, i) else { break; };
            let (_, next, _) = slot_decode(meta);
            if cur == target {
                if prev == NO_NEXT {
                    inner.head = next;
                } else {
                    let pi = prev as usize;
                    if let Some(pm) = slot_meta_of(words, pi) {
                        let (pq, _, pu) = slot_decode(pm);
                        let base = pi * WAITER_WORDS_PER_SLOT;
                        if base + 1 < words.len() {
                            words[base + 1].store(slot_meta(pq, next, pu), Ordering::Relaxed);
                        }
                    }
                }
                clear_slot(words, i);
                inner.waiting = inner.waiting.saturating_sub(1);
                return true;
            }
            prev = cur;
            cur = next;
        }
        false
    }

    /// `(blocks, wakes, empty_wakes, 仍在链上的槽数)`。判据用它对账，不靠串口猜。
    pub fn stats(&self) -> (u64, u64, u64, usize) {
        let mut g = self.0.lock();
        let inner = g.get();
        (inner.blocks, inner.wakes, inner.empty_wakes, inner.waiting)
    }
}

/// 按编号取队列；尚未引导返回 None（调用方必须处理，不许 unwrap）。
pub fn wait_queue(id: u8) -> Option<&'static WaitQueue> {
    let qs = WAIT_QUEUES.get()?;
    qs.view.get(id as usize)
}

const UNHELD: u64 = u64::MAX;

pub struct IrqSpinLock<T> {
    locked: AtomicUsize,
    held_by: AtomicU64,
    rank: LockRank,
    /// ADR-081 决策 2：这把锁**是否从不在中断上下文取**。true 才允许在自旋等它时开窗。
    /// 唯一依据来源是 `docs/architecture/lock-order.md` 的"是否在中断上下文取"那一列。
    never_taken_in_isr: bool,
    data: UnsafeCell<T>,
}


/// **不关中断的自旋锁**（ADR-191 补记）。
///
/// ## 为什么需要它
///
/// `IrqSpinLock::lock()` 无条件 `save_and_cli()`（见 `lock` 的实现），所以**持锁期间中断进不来**。
/// 对绝大多数临界区这是对的（简单、不会自死锁）。但有一类临界区**必须让中断进来**：
///
/// **块设备传输 + 等完成中断**。`t_irq_ahci` 的判据是「开中断后 ISR 真的进过」
/// （`ahci::isr_entry() > 0`），而传输要互斥。用 `IrqSpinLock` 就变成
/// 「互斥了，但中断永远进不来」⇒ 判据 `开中断到过=false`（实测，4/4 失败）。
///
/// ## 为什么这样是安全的
///
/// 1. **它不在中断里取**：AHCI 的 ISR 只读端口寄存器与计数，不调 `transfer`。
///    若将来 ISR 要调，必须换回 `IrqSpinLock`（那会自死锁）。
/// 2. **临界区里不分配内存**：`transfer_inner` 只用 MMIO 与固定栈缓冲。
/// 3. **不自死锁**：中断处理不取这把锁 ⇒ 中断里没有第二个获取者。
///
/// ## 代价（如实记）
///
/// 持锁期间中断可以进来，所以**临界区必须假设自己被随时打断**。
/// `transfer_inner` 的每一步都是「读/写本端口的寄存器 + 自旋等 PxCI」，
/// 被打断只影响延迟，不影响正确性。
static OPEN_DEPTH: [AtomicUsize; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { AtomicUsize::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];
static OPEN_TERM_PENDING: [AtomicBool; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { AtomicBool::new(false) }; crate::arch::x86_64::cpu::MAX_CPUS];
static OPEN_SWITCH_DEFERS: AtomicUsize = AtomicUsize::new(0);
static OPEN_TERM_DEFERS: AtomicUsize = AtomicUsize::new(0);
static OPEN_FORCED_RESCHED: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn open_lock_depth(cpu: usize) -> usize {
    OPEN_DEPTH[cpu].load(Ordering::Acquire)
}

pub(crate) fn note_open_lock_switch_defer() {
    OPEN_SWITCH_DEFERS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn request_open_lock_termination(cpu: usize) -> bool {
    OPEN_TERM_PENDING[cpu].store(true, Ordering::Release);
    let locked = OPEN_DEPTH[cpu].load(Ordering::Acquire) != 0;
    if locked {
        OPEN_TERM_DEFERS.fetch_add(1, Ordering::Relaxed);
    }
    locked
}

pub(crate) fn cancel_open_lock_termination(cpu: usize) {
    OPEN_TERM_PENDING[cpu].store(false, Ordering::Release);
}

pub(crate) fn open_lock_stats() -> (usize, usize, usize) {
    (
        OPEN_SWITCH_DEFERS.load(Ordering::Relaxed),
        OPEN_TERM_DEFERS.load(Ordering::Relaxed),
        OPEN_FORCED_RESCHED.load(Ordering::Relaxed),
    )
}

pub struct OpenSpinLock<T> {
    locked: AtomicUsize,
    rank: LockRank,
    data: UnsafeCell<T>,
}

/// `OpenSpinLock` 的 guard：设备等待期间保持调用方的 IF 状态，只有 CAS/rank/深度
/// 元数据在短暂 IF=0 窗口内发布与回收（ADR-255）。
pub struct OpenGuard<'a, T: Send> {
    lock: &'a OpenSpinLock<T>,
    /// 取锁前的 `INNERMOST`，Drop 时**还原成它**（不是无条件清 0）。
    prev_rank: u8,
    slot: usize,
    _not_send: PhantomData<*mut ()>,
}

impl<T: Send> OpenSpinLock<T> {
    /// `rank` 与 `IrqSpinLock` 共用同一套等级（`INNERMOST` 记账也共用）。
    pub const fn new(rank: LockRank, v: T) -> Self {
        Self { locked: AtomicUsize::new(0), rank, data: UnsafeCell::new(v) }
    }

    pub fn rank(&self) -> LockRank {
        self.rank
    }

    /// 外层 rank 合法时才等待获取；非法嵌套在 CAS 前拒绝，不污染锁状态。
    pub fn lock_checked(&self) -> Option<OpenGuard<'_, T>> {
        let slot = cpu_slot();
        let outer = INNERMOST[slot].load(Ordering::Relaxed);
        if outer != 0 && self.rank.0 <= outer {
            return None;
        }
        Some(self.lock())
    }

    /// 取锁。设备等待期间不关 IF；CAS 与元数据发布本身在短暂 IF=0 窗口内完成。
    pub fn lock(&self) -> OpenGuard<'_, T> {
        ACQUIRES.fetch_add(1, Ordering::Relaxed);
        let slot = crate::arch::x86_64::cpu::self_slot();
        let _ = cpu_token();
        loop {
            let flags = save_and_cli();
            if self.locked.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok() {
                let prev_rank = INNERMOST[slot].swap(self.rank.0, Ordering::Relaxed);
                OPEN_DEPTH[slot].fetch_add(1, Ordering::AcqRel);
                if self.rank.0 <= prev_rank && prev_rank != 0 {
                    ORDER_VIOLATIONS.fetch_add(1, Ordering::Relaxed);
                    crate::log_fatal!(
                        "L4 sync: 锁序违规，外层 rank={}({}) 本次 rank={}({})",
                        prev_rank, LockRank(prev_rank).name(), self.rank.0, self.rank.name()
                    );
                    crate::exit::finish(crate::exit::Code::ExceptionFatal);
                }
                restore_flags(flags);
                return OpenGuard { lock: self, prev_rank, slot, _not_send: PhantomData };
            }
            restore_flags(flags);
            // **不做超时判**（如实记）：设备等待自身有界；这里只等互斥位。
            core::hint::spin_loop();
        }
    }
}

impl<T: Send> OpenGuard<'_, T> {
    pub fn get(&mut self) -> &mut T {
        // SAFETY: 持锁期间独占；`OpenSpinLock` 的临界区约束见类型文档。
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T: Send> Drop for OpenGuard<'_, T> {
    fn drop(&mut self) {
        let flags = save_and_cli();
        INNERMOST[self.slot].store(self.prev_rank, Ordering::Relaxed);
        self.lock.locked.store(0, Ordering::Release);
        let depth = OPEN_DEPTH[self.slot].fetch_sub(1, Ordering::AcqRel);
        let resched = depth == 1 && OPEN_TERM_PENDING[self.slot].swap(false, Ordering::AcqRel);
        restore_flags(flags);
        if resched {
            OPEN_FORCED_RESCHED.fetch_add(1, Ordering::Relaxed);
            crate::arch::x86_64::trap::resched_self();
        }
    }
}
// SAFETY: `data` 只能在持有 `locked` 时访问，因此 T: Send 即可跨线程共享。
// 注意这只覆盖"互斥"，不覆盖 M3b 的多核 TLB/内存序问题（那需要 §6.6 的 shootdown）。
unsafe impl<T: Send> Sync for IrqSpinLock<T> {}
/// SAFETY: 与 `IrqSpinLock` 同一理由 —— `locked` 是原子量；`data` 只在 `OpenGuard`
/// 存活期间通过 `get(&mut self)` 可变访问，而同一时刻只有一个 guard（互斥由 `locked` 保证）。
unsafe impl<T: Send> Sync for OpenSpinLock<T> {}


#[must_use = "丢弃守卫会立即释放锁，等于什么都没锁（§7.1 R16）"]
pub struct IrqGuard<'a, T: Send> {
    lock: &'a IrqSpinLock<T>,
    /// 获取前的 RFLAGS。释放时**整份恢复**而不是无脑 `cli`：
    /// 在 IF 本来就为 0 的路径里嵌套获取，恢复成 0 才对。
    flags: u64,
    /// 获取前的"当前最深锁等级"。**必须在 Drop 里还原**：
    /// 不还原的话，锁依次获取两次就会被当成嵌套（10 <= 10）而误报 L4——
    /// 这个错今天真的把正常构建打成了 39，就是这么来的。
    prev_rank: u8,
    /// 守卫属于哪个 CPU。等级栈是 per-CPU 的（见 `INNERMOST`），
    /// 所以还原时必须回到**获取时那个 CPU** 的那一份上——守卫不可能跨 CPU 移交，
    /// 持锁期间本 CPU 的 IF=0，不会有第二次调度把它带走。
    slot: usize,
}

impl<'a, T: Send> IrqGuard<'a, T> {
    pub fn get(&mut self) -> &mut T {
        // SAFETY: 持有本守卫期间只有本 CPU 能进入（IF=0 且 locked 已置），
        // 且本类型不实现 Clone/Copy，生命周期由借用检查器限制在作用域内。
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T: Send> Drop for IrqGuard<'_, T> {
    fn drop(&mut self) {
        // 顺序很重要：先清 held_by，再放锁，最后恢复标志。
        // 先还原本 CPU 的锁序栈，再放锁：顺序反了不会出错，但会让人怀疑"释放后还有窗口"
        INNERMOST[self.slot].store(self.prev_rank, Ordering::Relaxed);
        self.lock.held_by.store(UNHELD, Ordering::Relaxed);
        // 写 0 是解锁的唯一约定入口（本模块不对外暴露 locked）
        self.lock.locked.store(0, Ordering::Release);
        restore_flags(self.flags);
    }
}

#[inline]
fn save_and_cli() -> u64 {
    let f: u64;
    // 这里**不能**换成 `save_flags() + instructions::cli()`：那会在"读到旧值"与"清 IF"
    // 之间留一个插入点；虽然中断服务程序会恢复 EFLAGS，但"保存的是哪一刻的标志"
    // 就不再能一眼看出。读旧值与清 IF 必须同在一次 `asm!` 里。
    // 没有 `options(may_unwind)`：本内核 panic=abort（ADR-005），不存在穿过 asm 的展开，
    // 而且这个选项在本工具链上是 unstable。
    // SAFETY: pushfq 把 EFLAGS 压栈再 pop 进寄存器，只读写 [rsp] 这 8 字节，不改栈指针
    unsafe {
        core::arch::asm!(
            "pushfq",
            "pop {r}",
            "cli",
            r = out(reg) f
        );
    }
    f
}

/// ADR-081 决策 3：自旋等锁期间开窗用的 `sti`/`cli`。
/// **不碰 per-CPU 的 IF 牌**（与 `save_and_cli` 同一姿态）：走 apic 会新增 sync→arch 环内站点、
/// 撞 ADR-044 棘轮；改调 `crate::instructions` 则是**环外**单向边——第二十八片把它从
/// `arch/x86_64/` 挪到 crate 根，正是为了让本模块能用上它而不再自带 `asm!`。
/// 代价见 ADR-081 决策 3——换人时 `if_patch` 按牌覆盖，所以牌与硬件的不一致
/// 是瞬态且自愈的；把 `sti` 放在**每轮自旋开头**就能在被换回来（牌=0）后重新开窗。
#[inline]
fn open_window_raw() {
    // 调用方保证此刻**未持任何 rank>=6 的锁**（ADR-081 决策 1 的条件 2），
    // 所以中断里取 TIMER(6)/RUNQ(8) 不构成锁序违规。
    instructions::sti();
}

#[inline]
fn close_window_raw() {
    // 同上。CAS 成功后立刻调它，回到"持锁者永不 IF=1"的不变量。
    instructions::cli();
}

#[inline]
fn restore_flags(f: u64) {
    // SAFETY: popfq 把获取前保存的整份 EFLAGS 恢复回去；不访存、不动栈指针
    unsafe { core::arch::asm!("push {r}", "popfq", r = in(reg) f) };
}

/// 持有者令牌 = **本 CPU 的 LAPIC id**。
///
/// 为什么不能用栈帧地址：同一次自死锁（同一任务在两个不同栈帧里拿同一把锁）
/// 会产生两个不同地址，于是"重入"判不出来，只剩关中断自旋——表现是卡到
/// 自旋计数溢出才叫，归因极难。用 CPU 号则不同：持锁期间 IF=0，本 CPU 上
/// 不可能有第二个上下文进来，所以"同一 CPU 再次获取"必然就是自死锁。
/// APIC 还没初始化时退到 0（启动早期所有锁都在 BSP 上，这是正确的）。
#[inline]
fn cpu_token() -> u64 {
    crate::arch::x86_64::apic::self_id()
}

// ----------------------------------------------------------------- lockdep

/// 当前 CPU 槽位；非法嵌套检查与 guard 生命周期共用同一入口。
fn cpu_slot() -> usize {
    crate::arch::x86_64::cpu::self_slot()
}

/// 每个 CPU 各自的"当前最深锁等级"。
///
/// **必须 per-CPU**：这是一张嵌套栈，而嵌套只发生在同一个 CPU 上。用全局一份时，
/// A 核拿堆锁(10) → 释放 → B 核拿 VMM(20) → B 核再拿堆锁之外的任何一把，
/// 读到的"外层等级"可能是 A 核留下的残值，于是 `10 <= 20` 这种根本不存在嵌套的
/// 组合会被报成锁序违规（M3b 放 AP 之后就是随机红）。
/// 释放守卫时还原的是**本 CPU** 的那一份，见 `IrqGuard::drop`。
static INNERMOST: [AtomicU8; crate::arch::x86_64::cpu::MAX_CPUS] = [const { AtomicU8::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];
static ORDER_VIOLATIONS: AtomicUsize = AtomicUsize::new(0);
static REENTRANT_HITS: AtomicUsize = AtomicUsize::new(0);
static ACQUIRES: AtomicUsize = AtomicUsize::new(0);
// 跨 CPU 竞争的账：真正等过锁的次数、自旋总数、最长一次的等待周期、看门狗到期的次数。
// 这五个数就是"锁在多核下被验证过"的证据；没有它们，"acquires=431 violations=0"
// 只证明了一件事：一台机器上没人跟自己抢。
static WAIT_EVENTS: AtomicUsize = AtomicUsize::new(0);
static WAIT_SPINS_TOTAL: AtomicUsize = AtomicUsize::new(0);
static WAIT_MAX_CYCLES: AtomicU64 = AtomicU64::new(0);
static WAIT_TIMEOUTS: AtomicUsize = AtomicUsize::new(0);
// may_open 路径中，CAS 成功时若中断窗口仍开着，锁已可见但 held_by 尚未发布。
// 这个计数必须恒为 0；非 0 表示旁观者可能看到 locked=1 / held_by=UNHELD。
static OPEN_WINDOW_CAS_SUCCESSES: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn open_window_cas_successes() -> usize {
    OPEN_WINDOW_CAS_SUCCESSES.load(Ordering::Relaxed)
}

/// 等锁看门狗（§7.1 R16 的"有界自旋"、§9.6 的看门狗配对）。
///
/// 定在周期数而不是毫秒上：持有者此刻可能正在吐一行串口日志，而"多久算卡死"必须
/// 明显大于**最慢的一次合法持锁**。200M 周期在本机（tsc≈3.33 GHz）约 60 ms，
/// 在 1 GHz 的机器上是 200 ms；用例打印换算值，但不拿它当判据。
pub const LOCK_WATCHDOG_CYCLES: u64 = 200_000_000;

#[derive(Clone, Copy)]
pub struct Stats {
    pub acquires: usize,
    pub order_violations: usize,
    pub reentrant_hits: usize,
    pub wait_events: usize,
    pub wait_spins_total: usize,
    pub wait_max_cycles: u64,
    pub wait_timeouts: usize,
}

pub fn stats() -> Stats {
    Stats {
        acquires: ACQUIRES.load(Ordering::Relaxed),
        order_violations: ORDER_VIOLATIONS.load(Ordering::Relaxed),
        reentrant_hits: REENTRANT_HITS.load(Ordering::Relaxed),
        wait_events: WAIT_EVENTS.load(Ordering::Relaxed),
        wait_spins_total: WAIT_SPINS_TOTAL.load(Ordering::Relaxed),
        wait_max_cycles: WAIT_MAX_CYCLES.load(Ordering::Relaxed),
        wait_timeouts: WAIT_TIMEOUTS.load(Ordering::Relaxed),
    }
}


pub fn order_violations() -> usize {
    ORDER_VIOLATIONS.load(Ordering::Relaxed)
}

pub fn reentrant_hits() -> usize {
    REENTRANT_HITS.load(Ordering::Relaxed)
}

impl<T: Send> IrqSpinLock<T> {
    /// 任务上下文锁（**默认**）：从不在中断里取 ⇒ 等它时可以开窗（ADR-081 决策 1/2）。
    pub const fn new(rank: LockRank, v: T) -> Self {
        Self { locked: AtomicUsize::new(0), held_by: AtomicU64::new(UNHELD), rank, never_taken_in_isr: true, data: UnsafeCell::new(v) }
    }

    /// **中断上下文也会取的锁**（WAITQ/TIMER/RUNQ）：等它时**不许**开窗，
    /// 否则自己的 tick 进来再取同一把锁就是自死锁（ADR-081 §205 的推导）。
    pub const fn new_isr_taken(rank: LockRank, v: T) -> Self {
        // 负样本（ADR-081 决策 2）：把 TIMER 误标成"从不在中断里取" ⇒ 等它时开窗会自死锁。
        // 在构造器里按 rank 做 cfg 二选一，避免去复制多行的数组字面量（那样会破坏语法，本轮踩过）。
        #[cfg(feature = "fault-timer-marked-taskonly")]
        let never = rank.0 != RANK_TIMER.0;
        #[cfg(not(feature = "fault-timer-marked-taskonly"))]
        let never = false;
        Self { locked: AtomicUsize::new(0), held_by: AtomicU64::new(UNHELD), rank, never_taken_in_isr: never, data: UnsafeCell::new(v) }
    }

    pub fn rank(&self) -> LockRank {
        self.rank
    }

    /// 外层 rank 合法时才等待获取；非法嵌套在 CAS 前拒绝，不污染锁状态。
    pub fn lock_checked(&self) -> Option<IrqGuard<'_, T>> {
        let outer = INNERMOST[cpu_slot()].load(Ordering::Relaxed);
        if outer != 0 && self.rank.0 <= outer {
            return None;
        }
        Some(self.lock())
    }

    /// 关中断获取。重入、看门狗到期、违反锁序**当场升 L4**（§9.2：继续跑就是不可恢复的状态）。
    ///
    /// M3b 放 AP 之后，"被别人持有"从**故障**变成了**合法路径**，所以这段整个重写：
    /// * 旧实现里 CAS 失败（预读说空闲却被抢走）直接 L4。单机成立，多核不成立——
    ///   另一个 CPU 完全可能在我们预读和 CAS 之间拿走锁，那是一次正常竞争，不是状态被写坏。
    /// * 旧实现的自旋上限是"计数溢出 2^32 次"，那不是看门狗，是最后一次兜底；
    ///   现在按时间界判，并把"等过锁"这件事本身记成数字（`wait_events` 等），
    ///   否则"锁验证过了"这句话没有证据可指。
    pub fn lock(&self) -> IrqGuard<'_, T> {
        ACQUIRES.fetch_add(1, Ordering::Relaxed);
        let flags = save_and_cli();
        let token = cpu_token();
        let slot = crate::arch::x86_64::cpu::self_slot();
        let mut spins = 0u64;
        let mut window_open = false;
        let t0 = crate::tsc::now();
        // ADR-081 决策 1：**三条件**——目标锁从不在 ISR 取、此刻最内层等级 < TIMER(6)、只在自旋内开。
        // 条件 2 是硬约束：持 HEAP(10) 等 VMM 时若开窗，tick 取 TIMER(6) 会撞 `外层 rank=10 本次 rank=6`。
        #[cfg(not(feature = "fault-open-no-rank-guard"))]
        let may_open = self.never_taken_in_isr && INNERMOST[slot].load(Ordering::Relaxed) < RANK_TIMER.0;
        // 负样本：去掉条件②（等级闸），只留标志。正常构建里这行不存在。
        #[cfg(feature = "fault-open-no-rank-guard")]
        let may_open = self.never_taken_in_isr;
        loop {
            #[cfg(feature = "fault-lock-open-before-cas")]
            if may_open {
                open_window_raw();
                window_open = true;
            }
            if self.locked.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok() {
                if window_open {
                    OPEN_WINDOW_CAS_SUCCESSES.fetch_add(1, Ordering::Relaxed);
                }
                break;
            }
            #[cfg(not(feature = "fault-lock-open-before-cas"))]
            if may_open {
                open_window_raw();
                window_open = true;
            }
            core::hint::spin_loop();
            #[cfg(not(feature = "fault-lock-open-before-cas"))]
            if may_open {
                close_window_raw();
                window_open = false;
            }
            // CAS 失败有两种原因，必须分开：
            // (a) 本 CPU 已经持有 => 重入。IF 已经是 0，持有者永远不会让出，这是自死锁，当场叫。
            // (b) 别的 CPU 持有 => 合法竞争，自旋等它释放。
            let held = self.held_by.load(Ordering::Relaxed);
            if held == token {
                REENTRANT_HITS.fetch_add(1, Ordering::Relaxed);
                crate::log_fatal!("L4 sync: 重入获取 rank={} token={:#x}", self.rank.0, token);
                crate::exit::finish(crate::exit::Code::ExceptionFatal);
            }
            core::hint::spin_loop();
            spins += 1;
            // 每 256 次自旋才取一次 TSC：看门狗自己不能成为被测量的开销。
            // 代价是最坏情况下超出界限 256 次自旋才被看见，而界是 2e8 量级，可以忽略。
            if spins & 0xff == 0 && crate::tsc::now().wrapping_sub(t0) > LOCK_WATCHDOG_CYCLES {
                WAIT_TIMEOUTS.fetch_add(1, Ordering::Relaxed);
                crate::log_fatal!(
                    "L4 sync: 等锁超过看门狗 rank={} 等待者 token={:#x} 持有者 token={:#x} 自旋={}",
                    self.rank.0, token, held, spins
                );
                crate::exit::finish(crate::exit::Code::ExceptionFatal);
            }
        }
        if may_open {
            // CAS 已成功 ⇒ 立刻关回，恢复"持锁者永不 IF=1"。下面才动 INNERMOST/held_by。
            close_window_raw();
        }
        if spins > 0 {
            // 真的为别人等过一次锁：把这件事记进数字，供用例判断"跨核竞争确实发生过"
            let waited = crate::tsc::now().wrapping_sub(t0);
            WAIT_EVENTS.fetch_add(1, Ordering::Relaxed);
            WAIT_SPINS_TOTAL.fetch_add(spins as usize, Ordering::Relaxed);
            WAIT_MAX_CYCLES.fetch_max(waited, Ordering::Relaxed);
        }
        // 以下两件事**必须在抢占成功之后**做（§7.1 R16）
        let prev_rank = INNERMOST[slot].swap(self.rank.0, Ordering::Relaxed);
        if self.rank.0 <= prev_rank && prev_rank != 0 {
            ORDER_VIOLATIONS.fetch_add(1, Ordering::Relaxed);
            crate::log_fatal!(
                "L4 sync: 锁序违规，外层 rank={}({}) 本次 rank={}({})",
                prev_rank, LockRank(prev_rank).name(), self.rank.0, self.rank.name()
            );
            crate::exit::finish(crate::exit::Code::ExceptionFatal);
        }
        self.held_by.store(token, Ordering::Relaxed);
        IrqGuard { lock: self, flags, prev_rank, slot }
    }

    /// 只在"确定没被持有"时用一次；不改变标志位。返回 None 表示已有人持有。
    ///
    /// 多核下这条路径的语义就是它的名字：**试一次**。竞争失败不记账、不自旋。
    pub fn try_lock(&self) -> Option<IrqGuard<'_, T>> {
        let flags = save_and_cli();
        if self.locked.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_err() {
            restore_flags(flags);
            return None;
        }
        let slot = crate::arch::x86_64::cpu::self_slot();
        let prev_rank = INNERMOST[slot].swap(self.rank.0, Ordering::Relaxed);
        if self.rank.0 <= prev_rank && prev_rank != 0 {
            ORDER_VIOLATIONS.fetch_add(1, Ordering::Relaxed);
        }
        self.held_by.store(cpu_token(), Ordering::Relaxed);
        Some(IrqGuard { lock: self, flags, prev_rank, slot })
    }
}
