//! `FrameCache` 的宿主测试台（ADR-864，阶段 B 第四片）。
//!
//! [`FrameCache`] 是内核 `memory/mm.rs` 正在用的页帧号栈；这里用 `#[path]` 引
//! `kernel/src/memory/pcp.rs` 原文，不复制源码。内核侧另由 `t_alloc_free_returns_frames`
//! 的 PCP 自检在 QEMU 里对账缓存命中、全局扫描跳过与清空回基线。

#![cfg_attr(not(test), no_std)]

/// 内核里那一份 `FrameCache` 的原文。**不是拷贝**：`#[path]` 指向 `kernel/src/memory/pcp.rs`。
#[path = "../../../kernel/src/memory/pcp.rs"]
pub mod pcp_impl;

pub use pcp_impl::FrameCache;