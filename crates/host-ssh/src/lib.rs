//! ADR-381：SSH 协议子集（RFC 4251-4254）的纯逻辑层。
//!
//! ## 本 crate 的边界
//!
//! **只做协议逻辑**：报文编解码、密钥交换的状态机、认证的状态机。
//! 不做 socket、不做线程、不做文件系统 —— 那些是调用方的事。
//!
//! 这样它既能被内核外的宿主机程序用（`cargo test`），
//! 也能被将来的用户态 SSH 服务用（`no_std` 友好）。

#![no_std]
#![forbid(unsafe_code)]

pub mod auth;
pub mod channel;
pub mod cipher;
pub mod kdf;
pub mod kexinit;
pub mod kex;
pub mod server;
#[cfg(test)]
mod tests;
pub mod wire;

/// 协议版本串（RFC 4253 §4.2）。
pub const PROTO_VERSION: &[u8] = b"SSH-2.0-Aurora_1.0";
