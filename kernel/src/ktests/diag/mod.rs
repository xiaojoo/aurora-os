//! 诊断、崩溃与时间（`.ktests` 段的一格）。
//!
//! 门控条件逐条照搬自重构前的 `ktests/mod.rs`——它决定这一档编译哪些用例，
//! 改它等于改判定表覆盖的用例集。

mod crash;
/// ADR-392：G5 输入事件族的编码判据。
mod input_event;
/// **ADR-477**：第一个 ring3 的 AUI 应用（计算器）。
mod auicalc;
/// ADR-393：用户态 SSE 上下文端到端。
#[cfg(feature = "handles")]
mod user_sse;
/// ADR-406：WP-6 L0 量化 MLP 推理的数值一致性。
#[cfg(feature = "handles")]
mod mlp;
#[cfg(feature = "kdump-ap-probe")]
mod capture;
#[cfg(feature = "handles")]
mod logread;
#[cfg(feature = "handles")]
mod uptime;
#[cfg(feature = "pvclock-probe")]
mod pvclock;
mod time;
mod state;
/// ADR-810：内核设置配置服务（sysctl）与输入消费面。
mod sysctl;
/// ADR-829：任务监视接口（taskmon）—— 快照/保护/记账判据。
mod taskmon;
