//! `Once<T>`：**启动期写一次、之后只读**的静态槽（ADR-760 第六片）。
//!
//! ## 为什么它不放在 `sync`
//!
//! `Once<T>` 是同步原语，第一版确实写进了 `sync/mod.rs`。但 `check-module-interfaces`
//! 当场红：`pci` 与 `sync` 已经同在一个强连通分量里（`baseline.known_scc` 的第一个分量），
//! 于是 `pci -> sync` 是一条**环内新边**，被 ADR-044 的棘轮拒绝
//! （`环内边 network->sync 站点数 6 > 登记 5` 那类判据）。
//!
//! 那条棘轮是"消环进度"的唯一守门人，不该为了一个 90 行的类型破例——`display` 那一节
//! 早就写下同样的判断（宁可另立模块也不把 `pci->memory` 顶上去）。所以 `Once` 独立成
//! 顶层模块：它只依赖 `core`，不在任何环里，`pci -> once` 是一条环外单向边。
//!
//! ## 它解决什么
//!
//! `bus/pci` 的 ECAM 与设备表、`bus/acpi` 的解析摘要与表登记表，都是"启动期写一次、
//! 之后只读"。给它们配 `IrqSpinLock` 等于**每次读都关中断取锁**——代价与语义都不对
//! （读发生在 probe、syscall、日志里，不是临界区）。所以这类不是"数据进锁"，
//! 而是"数据进一次性槽"：**读无锁，唯一的那一处写有明确的所有权**。
//!
//! 与 `irq/mod` 那种"ISR 里无锁读"的区别：这里写发生在**任何并发读者出现之前**
//! （单核启动期、AP 释放之前），一旦发布就永不改写；所以不需要锁，只需要
//! "发布/读取"这一对内存序。这条前提必须由调用方保证，写在每个 static 的注释里。

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU8, Ordering};

/// 三态：空 → 正在写 → 就绪。**没有"已消费"**——本类型永不重置、永不析构。
const ONCE_EMPTY: u8 = 0;
const ONCE_BUSY: u8 = 1;
const ONCE_READY: u8 = 2;

/// 写一次、之后只读的静态槽。
///
/// 用法：`static X: Once<T> = Once::new();`，启动期 `X.init(v)`，之后 `X.get()`。
/// `get` 是**无锁**的（一次 Acquire 读），所以可以出现在 ISR、probe、日志任何地方。
///
/// **不变量**：`state == ONCE_READY` ⇒ `v` 已被写入且此后再不被改写。
/// 由 `init` 的 CAS 保证唯一写者，由 `Release`/`Acquire` 保证读者看到的是写完的值。
/// 与 `spin::Once` 的差别：没有闭包重入的复杂度（本仓库的用例都是"直接给值"），
/// 也没有 `Drop`——`T` 随 static 活到关机。
pub struct Once<T> {
    state: AtomicU8,
    v: UnsafeCell<MaybeUninit<T>>,
}

// SAFETY: `Once<T>` 对外只暴露两种操作——`init` 用 CAS 保证全系统只有一个写者，
// 且写发生在 `ONCE_READY` 发布之前（Release）；`get` 只在读到 `ONCE_READY`（Acquire）
// 之后才构造 `&T`。因此 `&T` 的共享是安全的，前提是 `T: Sync`；值的跨线程转移
// 只发生在 `init` 一次，前提是 `T: Send`。两者都由这里的 bound 表达。
unsafe impl<T: Send + Sync> Sync for Once<T> {}

impl<T> Once<T> {
    /// 空槽。`const`：可以直接放在 `static` 上，不需要 lazy 初始化。
    pub const fn new() -> Self {
        Self { state: AtomicU8::new(ONCE_EMPTY), v: UnsafeCell::new(MaybeUninit::uninit()) }
    }

    /// 已就绪则给引用，否则 `None`。**无锁**（一次 Acquire 读）。
    #[inline]
    pub fn get(&self) -> Option<&T> {
        if self.state.load(Ordering::Acquire) != ONCE_READY {
            return None;
        }
        // SAFETY: 读到 ONCE_READY 意味着 init 的 `write` 已在 Release 之前完成，
        // 且此后没有任何路径再写 `v`（init 只在 EMPTY→BUSY 的 CAS 成功时写一次）。
        Some(unsafe { (*self.v.get()).assume_init_ref() })
    }

    /// 是否已发布。判据用；语义等同 `get().is_some()` 但不构造引用。
    #[inline]
    pub fn is_ready(&self) -> bool {
        self.state.load(Ordering::Acquire) == ONCE_READY
    }

    /// 第一次写入。**已经就绪就返回 `Err(v)`**，把值还给调用方——
    /// 不静默丢弃，因为"重复初始化"在启动编排里是一个值得看见的事实（与 `register` 回 `false` 同律）。
    ///
    /// 若另一个 CPU 正在写（`ONCE_BUSY`），自旋等它落地再返回 `Err(v)`：
    /// 本仓库的写者都在单核启动期，这条分支今天不可达，但它让对方**不会**看到半写的值。
    pub fn init(&self, v: T) -> Result<(), T> {
        if self
            .state
            .compare_exchange(ONCE_EMPTY, ONCE_BUSY, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            while self.state.load(Ordering::Acquire) == ONCE_BUSY {
                core::hint::spin_loop();
            }
            return Err(v);
        }
        // SAFETY: CAS 把 EMPTY 独占换成了 BUSY，此刻全系统只有本线程能进这一段；
        // 读者只有在 state 变 READY（下面的 Release store）之后才会构造 `&T`，
        // 所以这次 `write` 与任何读都不重叠。
        unsafe { (*self.v.get()).write(v) };
        self.state.store(ONCE_READY, Ordering::Release);
        Ok(())
    }

    /// 判据/重启用：把槽打回空。**只允许在没有读者时调**（用例之间）。
    ///
    /// 这里故意不做 `drop_in_place`：`T` 随 static 活着，本类型没有析构语义。
    /// 打回空之后旧值仍在原地，下一次 `init` 会覆盖它。
    // **ADR-760 第九片**：原来是 `#[cfg(feature = "ktests")]`，而 kernel 的 features 里
    // 根本没有 `ktests`（只有 `handles` 这些判据档）——也就是说它从来没被编译过，
    // 是个静默死代码。改成判据档的真名，产品档依旧不存在这个函数：
    // "运行期把已发布的值撤回"只能在测试里发生。
    #[cfg(feature = "handles")]
    pub fn reset_for_test(&self) {
        self.state.store(ONCE_EMPTY, Ordering::Release);
    }
}