//! 宿主测试夹具：用 `#[path]` 直引内核的 `sched/sigdefault.rs`（ADR-869）。
#![no_std]

#[path = "../../../kernel/src/sched/sigdefault.rs"]
pub mod sigdefault;