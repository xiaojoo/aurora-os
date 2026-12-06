//! 引导与固件表（`.ktests` 段的一格）。
//!
//! 门控条件逐条照搬自重构前的 `ktests/mod.rs`——它决定这一档编译哪些用例，
//! 改它等于改判定表覆盖的用例集。

mod acpi;
mod boot;
/// ADR-346 WP-1a：FPU 上下文管理（XSAVE/XRSTOR）。
mod fpu;
#[cfg(feature = "handles")]
mod pcienum;
