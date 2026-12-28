//! ADR-883 `root=` 命令行解析纯函数的宿主测试台。

#![cfg_attr(not(test), no_std)]

/// 内核里的 `root_arg` 原文。
#[path = "../../../kernel/src/filesystem/root_arg.rs"]
pub mod root_arg;
