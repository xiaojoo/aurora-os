//! `dyntable`（`BootTable` / `BootSlice<T>`）的宿主测试台（ADR-866，阶段 B 第五片）。
//!
//! ## 为什么不复制一份源码
//!
//! [`BootTable`] 与 [`BootSlice`] 的 `unsafe` 面（清零、`from_raw_parts`、
//! `from_raw_parts_mut`、`&*` 只读引用）是阶段 B 动态表的地基。验证它的唯一意义是
//! 验证内核里正在跑的那一份，所以这里用 `#[path]` 直接引入 `kernel/src/dyntable.rs`，
//! 不做复制、不改一行——内核那边一改，这里的测试与 miri 立刻跟着跑的是新代码。
//!
//! ## 它验什么
//!
//! * 未引导/空区域/重复 `adopt` 的行为与状态不变；
//! * `adopt` 只清零给定 `bytes`，然后才发布 `base`/`bytes`；
//! * `u32s`/`u64s`/`plain::<T>` 的对齐、长度溢出、零长度与越界一律返回空；
//! * `BootSlice::as_mut_slice` 的写回与 `BootSlice::get` 的只读共享引用；
//! * 跨线程在 `base` 的 `Release`/`Acquire` 之后能看到已发布区域。
//!
//! ## 它验不了什么
//!
//! 内核里 `adopt` 的 `va` 来自 `alloc_boot_contig` 的 HHDM 地址；宿主测试只提供
//! 一段 `Box<AlignedPage>` 的真实可写内存，不验证 PMM 页分配/连续性/永不归还语义。

#![cfg_attr(not(test), no_std)]

/// 内核里那一份 `dyntable` 的原文。**不是拷贝**：`#[path]` 指向 `kernel/src/dyntable.rs`。
#[path = "../../../kernel/src/dyntable.rs"]
pub mod dyntable_impl;

pub use dyntable_impl::{BootSlice, BootTable};