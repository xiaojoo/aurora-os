//! 调度与进程（`.ktests` 段的一格）。
//!
//! 门控条件逐条照搬自重构前的 `ktests/mod.rs`——它决定这一档编译哪些用例，
//! 改它等于改判定表覆盖的用例集。

mod sched;
#[cfg(feature = "handles")]
mod procinfo;
#[cfg(feature = "handles")]
mod prockill;
// ADR-270：83 号 proc_reap 的九格判据。
#[cfg(feature = "handles")]
mod proc_reap;
// ADR-271：stdio 预置状态（挂在 ProcEntry 上）的五格判据。
#[cfg(feature = "handles")]
mod stdio_state;
// ADR-893（S2.5a）：动态链接 ELF 解析判据。
#[cfg(feature = "dynlink")]
mod dynlink;
