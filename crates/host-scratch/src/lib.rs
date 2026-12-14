//! `Scratch<T>` 的宿主测试台（ADR-760 第二十六片）。
//!
//! ## 为什么不复制一份源码
//!
//! [`Scratch`] 是内核里**正在跑**的代码，验证它的唯一意义是验证那一份。
//! 所以这里用 `#[path]` 直接引入 `kernel/src/scratch.rs`，不做任何复制、不改一行——
//! 内核那边一改，这里的测试与 miri 立刻跟着跑的是新代码。
//!
//! ## 它验什么
//!
//! * 单线程语义：`new` 之后能看到初值、闭包的返回值原样透出、释放后可再次进入；
//! * **重入必须返回 `None`**——这是整个类型的核心断言，也是它和"注释约定"的唯一区别；
//! * 并发：多个线程反复 `with`，任一刻**至多一个**线程在闭包里；
//! * 交接可见性：写线程在闭包里写、读线程在**另一次**闭包里读，两者的 happens-before
//!   只来自 `busy` 的 `Release`/`Acquire`。把这两处内存序写弱，miri 会当场报数据竞争。
//!
//! ## 它验不了什么
//!
//! `with` 在闭包 panic 时**不复位 `busy`**：内核 `panic = "abort"`，进程直接结束，
//! 所以那里没有"下一个调用者"要面对这个状态。宿主是 unwind，于是这条行为在宿主上是
//! **可观察的**——`panic_leaves_it_busy` 把它记成事实，而不是记成期望。
//! 换句话说：本 crate **不**主张 `Scratch` 适合在 unwind 的环境里用。
//!
//! CI 的 miri job 里要带上 `-p host-scratch`（`.github/workflows/s1.yml`）。
//! 它比 `host-once` 更需要 miri：`Scratch` 的错法是"两个线程各拿一份 `&mut T`"，
//! 在单线程与 x86 的强内存模型下都不会暴露。

#![cfg_attr(not(test), no_std)]

/// 内核里那一份 `Scratch` 的原文。**不是拷贝**：`#[path]` 指向 `kernel/src/scratch.rs`。
#[path = "../../../kernel/src/scratch.rs"]
pub mod scratch_impl;

pub use scratch_impl::Scratch;