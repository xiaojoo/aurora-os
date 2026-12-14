//! `PerCpu<T, N>` 的宿主测试台（ADR-760 第二十片）。
//!
//! ## 为什么这里能测、测不了什么
//!
//! `PerCpu` 与 `Once` 的可验部分不一样：
//!
//! * **能验**：布局（每槽一条 cache line、槽之间地址不重叠）、互不干扰
//!   （写一个槽不动别的槽）、以及"不同槽可以被多个线程同时访问"——
//!   这正是 `unsafe impl Sync` 承诺的东西，miri 能判它有没有越界或数据竞争。
//! * **验不了**：`get(cpu)` 里的 `cpu` 是不是"当前 CPU"。内核里没有 per-CPU 段，
//!   "当前 CPU"是 arch 概念（`cpu::self_slot()` 读 APIC ID），宿主没有对应物。
//!   所以这条契约只能靠调用点自律 + 代码评审，不能靠 miri。
//!
//! 反过来说，这条边界本身就是这一片要写清楚的事：**我们把能机械验证的那一半
//! 从"整条规则"里切了出来**，剩下那一半写明在类型文档里，不再伪装成注释里的保证。
//!
//! 跑法：
//!
//! ```text
//! cargo test -p host-percpu
//! $env:MIRI_SYSROOT="H:/aurora-os/target/miri-sysroot"
//! cargo +nightly miri test -p host-percpu
//! ```

#![cfg_attr(not(test), no_std)]

/// 内核里那一份 `PerCpu` 的原文。**不是拷贝**：`#[path]` 指向 `kernel/src/percpu.rs`。
#[path = "../../../kernel/src/percpu.rs"]
pub mod percpu_impl;

pub use percpu_impl::PerCpu;