//! `PerCpu<T, N>`：**每个 CPU 一份**的静态槽（ADR-760 第二十片）。
//!
//! ## 它补的是 `Once<T>` 空出来的那一格
//!
//! `Once<T>` 管的是"全系统一份、写一次"；`IrqSpinLock<T>` 管的是"全系统一份、要排他"。
//! 中间还有一类：**每 CPU 各一份、彼此不相干**——`arch/x86_64/smp` 的 `AP_ARGS`
//! （每槽一份 `ApBoot`，BSP 写、对应的 AP 读）、`apic` 的每 CPU 状态、sched 的每 CPU
//! 运行队列。这一类原来一律写成 `UnsafeCell<T>` 数组 + `unsafe impl Sync`，
//! 于是每读写一次就是一个 unsafe，而"每个槽只有它的主人碰"这条规则只写在注释里。
//!
//! 这个类型把那条规则收进一处：**unsafe 只剩本文件的 3 处**（`Sync`、`get`、`set`），
//! 其余所有调用点都是安全代码。
//!
//! ## 它**不**提供什么
//!
//! * **不给内存序。** 槽是 `UnsafeCell`，不是原子量；`get`/`set` 之间没有
//!   happens-before。跨 CPU 的可见性必须由**交接协议自己的那一次 release/acquire**
//!   负责（`AP_ARGS` 是 `limine::release_mp_cpu` 的 release 语义）。
//!   这一点与 `Once<T>` 正相反：`Once` 的 `init`/`get` 自带 Acquire/Release，
//!   因为它要保证"发布之后谁都看得见完整值"；`PerCpu` 不管发布，只管布局。
//! * **不检查"你碰的是不是自己那份"。** 内核里没有 per-CPU 段的地址计算，
//!   `cpu` 由调用方给。给错了不会 panic（给越界才会），后果是别名 `&mut`——
//!   所以约定是：**只传 `cpu::self_slot()`，或者在明确的交接点传接收方**。
//!
//! ## 为什么每槽独占一条 cache line
//!
//! 每 CPU 一份的数据几乎总是"本 CPU 热写"的计数器/状态，两个槽落在同一条 cache line
//! 上就是**伪共享**：一个 CPU 写自己的槽，另一个 CPU 的 cache line 被 invalidate。
//! 代价是每个槽占 64 字节（8 个 CPU 也就 512 字节），换来的是不需要在调用点想这件事。
//! 这也是 `ApBoot` 原来那个 `#[repr(C, align(64))]` 的来由——现在它归 `PerCpu` 管。

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;

/// 一个槽：一个 CPU 的那份数据。`align(64)` 让相邻槽不共 cache line。
///
/// 里面是 `MaybeUninit<T>` 而不是 `T`，因为 `UnsafeCell<T>` 无论如何都不是 `Copy`
/// （标准库故意不给它实现），而 `const fn` 里的数组重复表达式需要元素类型可复制。
/// 用 `MaybeUninit` 就能写 `[const { Slot { v: UnsafeCell::new(MaybeUninit::uninit()) } }; N]`
/// 先把数组骨架搭出来，再用 const 循环逐槽写成 `init`。
/// 代价是 `get` 里多一次 `assume_init_ref`——由"唯一构造路径是 `new`、它填满所有槽"
/// 这条不变量兜住（本类型不提供 `new_uninit`，也没有 `Default`）。
#[repr(C, align(64))]
struct Slot<T> {
    v: UnsafeCell<MaybeUninit<T>>,
}

/// 每 CPU 一份的静态槽，`N` 是 CPU 槽位数（本仓库是 `cpu::MAX_CPUS`）。
///
/// 用法：
///
/// ```ignore
/// static AP_ARGS: PerCpu<ApBoot, MAX_CPUS> = PerCpu::new(ApBoot { .. });
/// // BSP 侧（写别人的槽）
/// AP_ARGS.set(slot, ApBoot { stack_top: top, .. });
/// // AP 侧（读自己的槽）
/// let a = AP_ARGS.get(cpu::self_slot());
/// ```
pub struct PerCpu<T, const N: usize> {
    slots: [Slot<T>; N],
}

// SAFETY: 本类型对外只有 `get`（`&T`）、`set`（整体覆盖）、`slot_ptr`（裸指针）三种操作，
// 都不做跨槽的读写。安全性依赖一条契约：**同一个槽在同一时刻只有一个 CPU 在访问**。
// 这条契约不是本类型能强制的（`cpu` 是调用方给的），但它成立时：
//   * 不同槽可以被不同线程同时访问——这是 `Sync` 要保证的部分；
//   * 槽里的 `T` 会从一个 CPU 交到另一个 CPU（handoff），所以要求 `T: Send`；
//   * `&T` 的共享只发生在同一槽的单一线程内，所以不额外要求 `T: Sync`。
// 换句话说：`PerCpu<T, N>: Sync` 等价于"N 份互不相干的 `T`，每份同一时刻一个线程"。
unsafe impl<T: Send, const N: usize> Sync for PerCpu<T, N> {}

impl<T, const N: usize> PerCpu<T, N> {
    /// 槽位数。编译期常量，运行期也能读（判据里要对账 `MAX_CPUS`）。
    pub const fn cpus(&self) -> usize {
        N
    }
}

impl<T: Copy, const N: usize> PerCpu<T, N> {
    /// 用同一个初值填满所有槽。`const`：直接放在 `static` 上，不需要 lazy 初始化。
    ///
    /// 要求 `T: Copy` 是为了能写 `[const { Slot::new(init) }; N]`——
    /// 非 `Copy` 的 `T` 没法在 const 上下文里复制 N 份（也没有 `Default` 可用）。
    /// `set` 也在这个 impl 里：对非 `Copy` 的 `T` 覆盖会静默泄漏旧值。
    pub const fn new(init: T) -> Self {
        let mut slots: [Slot<T>; N] =
            [const { Slot { v: UnsafeCell::new(MaybeUninit::uninit()) } }; N];
        let mut i = 0;
        while i < N {
            slots[i].v = UnsafeCell::new(MaybeUninit::new(init));
            i += 1;
        }
        Self { slots }
    }

    /// 取第 `cpu` 个槽。越界 panic（越界是程序错误，不是可以静默吞掉的情况）。
    ///
    /// **契约**：`cpu` 必须是本 CPU 的槽，或者一次已完成交接的接收方槽。
    #[inline]
    pub fn get(&self, cpu: usize) -> &T {
        // 走 `try_get` 而不是自己再写一遍 `unsafe`：本类型只剩 3 处 unsafe
        // （`Sync` 的 impl、`try_get`、`set`），这一处不在其中。
        match self.try_get(cpu) {
            Some(v) => v,
            None => panic!("PerCpu: cpu index out of range"),
        }
    }

    /// 同 `get`，越界回 `None`。给"槽位可能没配"的调用点用。
    #[inline]
    pub fn try_get(&self, cpu: usize) -> Option<&T> {
        if cpu >= N {
            return None;
        }
        // SAFETY: 同 `get`，索引已检查、槽已初始化。
        Some(unsafe { (*self.slots[cpu].v.get()).assume_init_ref() })
    }

    /// 整体覆盖第 `cpu` 个槽。
    ///
    /// **契约**：与 `get` 相同，且此刻没有别人持有这个槽的 `&T`。
    /// 之所以只提供"整体覆盖"而不提供 `get_mut`：后者会把 `&mut T` 交出去，
    /// 两个 CPU 同时拿到同一个槽的 `&mut` 就是 UB；整体覆盖把可写的窗口
    /// 压到一次赋值，调用方没法"拿着引用慢慢改"。
    #[inline]
    pub fn set(&self, cpu: usize, v: T) {
        assert!(cpu < N, "PerCpu: cpu index out of range");
        // SAFETY: 索引已检查；写窗口是一次赋值，前提同上。
        // 覆盖的是 `MaybeUninit` 本身而不是它里面的 `T`，所以不会 drop 旧值
        // （`T: Copy`，没有 drop glue）。
        unsafe { *self.slots[cpu].v.get() = MaybeUninit::new(v) };
    }

    /// 第 `cpu` 个槽的地址。给**必须把地址交给外部协议**的场合
    /// （`limine::release_mp_cpu` 的 `extra_argument` 就是这样一个协议）。
    ///
    /// 本函数是 safe 的：它只算地址，不解引用。解引用仍然是 unsafe，
    /// 但那一侧本来就在协议实现里、只此一处。
    #[inline]
    pub fn slot_ptr(&self, cpu: usize) -> *mut T {
        assert!(cpu < N, "PerCpu: cpu index out of range");
        self.slots[cpu].v.get() as *mut T
    }
}