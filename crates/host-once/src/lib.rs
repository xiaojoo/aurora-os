//! `Once<T>` 的宿主测试台（ADR-760 第六片）。
//!
//! ## 为什么不复制一份源码
//!
//! [`Once`] 是内核里**正在跑**的代码，验证它的唯一意义是验证那一份。
//! 所以这里用 `#[path]` 直接引入 `kernel/src/once.rs`，不做任何复制、不改一行——
//! 内核那边一改，这里的测试与 miri 立刻跟着跑的是新代码。
//!
//! 方向与 `host-tcp` 相反：`host-tcp` 是"源码在宿主、内核依赖它"；
//! 本 crate 是"源码在内核、宿主只读引用"，所以它**不在内核的依赖图里**，
//! 也不进 `check-nofloat` 的逐函数表。
//!
//! ## 它验什么
//!
//! * 单线程语义：空槽 → `init` → `get`；重复 `init` 回 `Err` 且**值被还回来**；
//! * 发布可见性：`init` 之后所有读者都能看到完整的 `T`（不是半写的）；
//! * 竞争：多个线程同时 `init`，**恰好一个成功**，其余拿回自己的值，
//!   最终 `get` 看到的是赢家那份——这条只有真并发（或 miri）才测得出来。
//!
//! CI 的 miri job 里要带上 `-p host-once`（`.github/workflows/s1.yml`）：
//! 内存序写错（比如把 `Release` 写成 `Relaxed`）在 x86 上常常照样过，
//! 只有 miri 的弱内存模型会当场抓。

#![cfg_attr(not(test), no_std)]

/// 内核里那一份 `Once` 的原文。**不是拷贝**：`#[path]` 指向 `kernel/src/once.rs`。
#[path = "../../../kernel/src/once.rs"]
pub mod once_impl;

pub use once_impl::Once;