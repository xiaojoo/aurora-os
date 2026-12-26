//! 大对象页槽策略的宿主测试台（ADR-867，阶段 B 第六片）。
//!
//! `#[path]` 直引 `kernel/src/memory/large.rs`：`slot_plan` / `align_up` 的
//! 每一格边界都在宿主上可复现，且与内核堆实际调用的是同一份源码。
//!
//! 跑法：
//!
//! ```text
//! cargo test -p host-large
//! MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly miri test -p host-large
//! ```

#![cfg_attr(not(test), no_std)]

#[path = "../../../kernel/src/memory/large.rs"]
pub mod large_impl;