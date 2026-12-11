//! TCP 可靠性纯函数层（S2 步骤 7）。
//!
//! ## 定位（务必读）
//! * **这个 crate 的大部分已经被内核真用**（下面是 2026-12-11 按 grep 数的**产品路径**点位，不含 ktests/）：
//!   cc::NewReno 13 处（tcp_conn.rs 的 pub cc、socket.rs 的 usable_to_send/cc_snd_una）；
//!   sack:: 22 处（tcp.rs 的选项序列化与 SackRx）；cookie:: 7 处；
//!   rto::Rto 4 处；reasm::Reasm<8> 5 处；window::SendWindow 3 处；isn:: 经 isn_source.rs 接线。
//! * **未接线的是重传记账，不是纯函数本身**：RetxState 仍旧只记**一段**（arm_retx 整条覆盖），
//!   而 socket.rs 的 RETX_BUF 是**全局一份** 1460 字节（ADR-205 未决 1）。要真正支持多段在途，
//!   需要每连接重传队列 + 发送窗口/在途字节记账 + 多段连续发送三件，那是重写发送侧。
//!   另外 cc 虽然真调用，但在 flight <= MSS 的形状下几乎不会触发慢启动/拥塞避免（行为与接入前一致）。
//! * 全部为**纯函数/纯数据**：不持锁、不碰表、不发包、不读时钟（时间由调用方以 µs 传入）。
//!
//! ## 序号比较
//! 一律用回绕安全的 `seq_lt/seq_le`（RFC 9293 §3.4：序号空间模 2^32）。
#![cfg_attr(not(test), no_std)]

pub mod rto;
pub mod retx;
pub mod window;
pub mod reasm;
pub mod cc;      // S4-1 NewReno（已接线：kernel/src/network/tcp_conn.rs 的 pub cc）
pub mod sack;    // S4-2 SACK（已接线：tcp.rs 的选项序列化与 SackRx）
pub mod cookie;  // S4-3 SYN cookie（已接线：tcp_conn.rs 的 cookie_prf）
pub mod isn;     // S4-4 ISN/临时端口（已接线 kernel/network/isn_source.rs）

/// a < b（模 2^32）。
#[inline] pub fn seq_lt(a: u32, b: u32) -> bool { (a.wrapping_sub(b) as i32) < 0 }
/// a <= b（模 2^32）。
#[inline] pub fn seq_le(a: u32, b: u32) -> bool { (a.wrapping_sub(b) as i32) <= 0 }
/// a > b。
#[inline] pub fn seq_gt(a: u32, b: u32) -> bool { seq_lt(b, a) }
/// a >= b。
#[inline] pub fn seq_ge(a: u32, b: u32) -> bool { seq_le(b, a) }

#[cfg(test)]
mod tests;
#[cfg(test)]
mod s1_boundary;
