//! 系统调用与用户态装载（`.ktests` 段的一格）。
//!
//! 门控条件逐条照搬自重构前的 `ktests/mod.rs`——它决定这一档编译哪些用例，
//! 改它等于改判定表覆盖的用例集。

mod syscall;
mod user;
#[cfg(feature = "pipe")]
pub(crate) mod pipe;
pub(crate) mod elf;

#[cfg(feature = "handles")]
mod sync;

#[cfg(feature = "sig-rt-probe")]
mod sig_rt;

#[cfg(feature = "sig-stress-probe")]
mod sig_stress;
