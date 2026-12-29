//! Aurora OS Ring3 磁盘工具共享库（ADR-896 / S3.2）：
//! `mkfs.aurora`、`parttool`、`aurora-install` 的 CLI 逻辑都在这里，
//! 真实二进制与探针（`installprobe`）调用同一份代码。

#![no_std]
#![forbid(unsafe_code)]
#![allow(missing_docs)]

pub mod args;
pub mod block;
pub mod install;
pub mod mkfs_tool;
pub mod out;
pub mod parttool;
pub mod store;

pub use install::install_main;
pub use mkfs_tool::mkfs_main;
pub use parttool::parttool_main;
pub use store::store_main;