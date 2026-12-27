//! AHCI 端口几何纯计算（ADR-882）的宿主测试台。
//!
//! 这里测的是 `kernel/src/driver/ahci_geom.rs` 的位图跨度、MMIO 端口块边界、
//! FIS 槽容量与上限分支；不假装能在宿主测真实 MMIO 读写或中断交付（那部分由内核 ktest 覆盖）。

#![cfg_attr(not(test), no_std)]

/// 内核里那份 `ahci_geom` 原文，不是拷贝。
#[path = "../../../kernel/src/driver/ahci_geom.rs"]
pub mod ahci_geom;
