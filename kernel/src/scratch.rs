//! 大块一次性借用缓冲：比分配器上限大，又不该常驻在锁里（ADR-760 第二十六片）。
//!
//! 这个类型收的是本仓库反复出现的第四种形状：**一块 32 KiB–101 KiB 的静态缓冲，
//! 产品路径上只有一个函数用，启动编排只调一次**。它既不能放栈（4 页内核栈会被打穿），
//! 也不能走分配器（`heap::LARGE_MAX = 2048`，按外部输入的大小分配第一次就走
//! `handle_alloc_error` ⇒ 整机 39）。
//!
//! 原来的写法是 `UnsafeCell<T>` + `unsafe impl Sync` + 每个使用点一句"单一访问者、
//! 借用不出本次调用"的注释。**那句话是约定，编译器不检查**；漏一次就是两个 `&mut`
//! 同时存在，而它不会报错、只会读出半写的字节。
//!
//! `Scratch<T>` 把约定变成运行时强制：借用只能通过 [`Scratch::with`] 拿到，活在闭包里、
//! 带不出去；第二次进入返回 `None`。
//!
//! ## 它不是锁
//!
//! 与 `IrqSpinLock` 的三条区别，每一条都有实际后果：
//!
//! * **不自旋**：被占用时立刻返回 `None`，所以不存在"持 A 等 B"的等待面，不参与锁序检查。
//! * **不关中断**：它保护的是"借用独占"，不是"数据一致性"；ISR 里进入也不会把 IF 搞乱。
//! * **重入是返回值而不是死锁**：调用方能看见 `None` 并自己决定怎么办。
//!
//! 这三条合起来意味着：**`with` 的闭包里可以调任何东西**（包括取锁、读盘），因为它不占着
//! 任何别人在等的东西。这正是 `BOOT_PKG_BUF` / `TUF_REGION` 那两处"持着缓冲读 25 次盘"
//! 能成立的前提——换成一把锁，那条读盘路径就会给锁序表新增两条边。
//!
//! ## 为什么是 `T: Send` 而不是 `T: Send + Sync`
//!
//! `Once<T>` 的 `Sync` 要求 `T: Send + Sync`，因为它的 `get()` 把 `&T` 交出去、可以被多个
//! 线程同时持有。`Scratch<T>` 只交 `&mut T`，且同一时刻只有一份——跨线程转移的只有
//! `&mut T`——所以 `T: Send` 就够。

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

/// 大块一次性借用缓冲。用法与边界见模块文档。
pub struct Scratch<T> {
    busy: AtomicBool,
    buf: UnsafeCell<T>,
}

// SAFETY: 唯一能拿到 `&mut T` 的路径是 `with`：它先 CAS 独占 `busy`，借用在闭包返回时
// 立刻复位。所以任何时刻最多存在一个 `&mut T`，而且它不跨线程（闭包在取到它的那个线程上
// 跑完）。`T: Send` 保证了"把这块数据从写它的线程交给读它的线程"是合法的。
unsafe impl<T: Send> Sync for Scratch<T> {}

impl<T> Scratch<T> {
    /// 构造。`const` 是为了能直接写进 `static`。
    pub const fn new(v: T) -> Self {
        Self {
            busy: AtomicBool::new(false),
            buf: UnsafeCell::new(v),
        }
    }

    /// 独占借用一次；**已经被占用时返回 `None`**，不自旋（见模块文档"它不是锁"）。
    ///
    /// 调用方应当把 `None` 当 bug：本类型的所有使用点都在启动期单线程路径上，
    /// 那里出现"已被占用"只可能是同一个函数被调了两次，不是正常的并发。
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        self.busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()?;
        // SAFETY: CAS 成功即独占（见上面 `impl Sync` 的论证），闭包返回后立刻复位。
        // `panic = "abort"` 已在 Cargo profile 里开着，所以不需要处理"闭包 panic 之后
        // `busy` 停在 true"——那种情况下进程已经结束了。
        let r = f(unsafe { &mut *self.buf.get() });
        self.busy.store(false, Ordering::Release);
        Some(r)
    }
}