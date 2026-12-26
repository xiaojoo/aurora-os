//! 内存层。`mm` / `heap` / `vmo` / `sysinfo` / `dyntable` 在这一层。
//!
//! 五者的共同点：它们都只回答"这块内存归谁"，不回答"哪个设备在用"。
//! `sysinfo` 放这里而不是 `diagnostics`：它读的是 `mm` 的页账，属于本层的出口。
//! `dyntable` 是 ADR-860 的启动期动态表框架：容量由调用方在引导期传入，不再写死 `MAX_*`。

pub(crate) mod dyntable;
pub(crate) mod heap;
pub(crate) mod mm;
pub(crate) mod sysinfo;
pub(crate) mod vmo;
