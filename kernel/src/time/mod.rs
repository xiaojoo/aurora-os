//! 时间层：PIT 标定的时钟与 TSC。
//!
//! 为什么两个文件而不是一个：`clock` 是**可以被判据引用的时间**（有标定、有上界），
//! `tsc` 是**只用于测成本的原语**（本机 `tsc_inv=false`，不可当墙钟）。
//! 合并会让"用 TSC 当时间"这件事在类型上变得合法，而它是这个仓库反复记过的坑。

pub(crate) mod clock;
#[cfg(feature = "acpi-reset-probe")]
pub(crate) mod rtc;
pub(crate) mod tsc;

/// 定时器子系统（ADR-201）：纯数据结构 + 独立推进。
pub mod timer;
