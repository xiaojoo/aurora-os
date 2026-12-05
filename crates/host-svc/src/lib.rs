//! S5c 用户态服务监督的纯函数层（ADR-269 §2.3）。
//!
//! ## 定位
//! * 只放**有状态**的监督逻辑：熔断（滑动窗口内重启次数）与按退出码决定的动作。
//! * 单元文件的解析（`Unit`/`parse_unit`/`next_delay`/`ParseErr`/`Restart` 及容量常量）
//!   已拆到 [`host_svc_unit`]（ADR-347）——那是因为它们把 `parse_unit` 的 `.rodata` 撑到
//!   4 GiB 镜像基址下爆 `R_X86_64_32S`，不是分层审美。
//! * **不含 syscall、不读时钟**：时间由调用方以毫秒传入；`init` 监督者（用户态 ring3）负责 `process_wait/sleep_ms`。
//! * **无堆、无 `unsafe`、任何输入不 panic**：所有读取走 `get()`，没有下标访问；容量全是编译期常量。
//!
//! ## 对手册案例 16 的更正
//! 手册的 `svc.recent.push(now_ms); svc.recent.retain(..)` 需要 `Vec`——用户态 `no_std` 没有分配器。
//! 这里改为**定长环**（[`Breaker`]，容量 [`RING_MAX`]）；`max_per_minute > RING_MAX` 的单元在解析期被**拒绝**，
//! 而不是静默截断（否则熔断会比声明的更松）。
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]



// ---- ADR-347：解析层在 host-svc-unit，这里**原样重导出**
//
// 为什么重导出而不是让调用方改 import：`user/init` 与 `svcprobe` 写的是 `host_svc::parse_unit`，
// 让它们改一遍等于把"拆分"变成"改调用方"，而拆分的目的是**不改行为**。
pub use host_svc_unit::{
    next_delay, parse_unit, ParseErr, Restart, Unit, BACKOFF_MAX, EXEC_MAX, NAME_MAX, RING_MAX,
    WINDOW_MS,
};
/// 进程结局（由监督者从 `process_wait` 的退出码折算）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// 退出码 0。
    Clean,
    /// 退出码非 0，或被 `process_kill`（内核口径：被杀的退出码恒为 1，见 `sched/mod.rs` 退出码寄存器注释）。
    Failed,
}

impl Exit {
    /// 由退出码折算。
    pub const fn from_code(code: u32) -> Self {
        if code == 0 { Exit::Clean } else { Exit::Failed }
    }
}

/// 监督动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// 不重启。
    None,
    /// `delay_ms` 之后重启。
    RestartAfter(u32),
    /// 熔断：窗口内次数超限，**不再重启**。
    MarkFailed,
}

/// 熔断环：记录最近若干次退出的时间戳（毫秒），窗口 [`WINDOW_MS`]。
#[derive(Clone, Copy, Debug)]
pub struct Breaker {
    ts: [u64; RING_MAX + 1],
    n: usize,
}

impl Breaker {
    /// 空环。
    pub const fn new() -> Self {
        Breaker { ts: [0; RING_MAX + 1], n: 0 }
    }
    /// 窗口内当前记录数（用于判据读数）。
    pub const fn len(&self) -> usize {
        self.n
    }
    /// 是否为空。
    pub const fn is_empty(&self) -> bool {
        self.n == 0
    }
    /// 记一次退出并返回**窗口内次数**（含本次）。窗口外的旧记录被丢弃。
    /// `now_ms` 回绕/倒退（`now < 旧记录`）时按"差为 0"处理（`saturating_sub`），不 panic。
    pub fn record(&mut self, now_ms: u64) -> usize {
        // 先挤掉窗口外的：保持升序，从头删。
        let mut keep = 0usize;
        let mut i = 0usize;
        while i < self.n {
            let t = self.ts.get(i).copied().unwrap_or(0);
            if now_ms.saturating_sub(t) < WINDOW_MS {
                if let Some(slot) = self.ts.get_mut(keep) {
                    *slot = t;
                }
                keep += 1;
            }
            i += 1;
        }
        self.n = keep;
        // 容量比 max_per_minute 的上限多 1：第 17 次必须还能留下证人，不能在第 16 次就丢最旧。
        if self.n == RING_MAX + 1 {
            let mut j = 1usize;
            while j < RING_MAX + 1 {
                let v = self.ts.get(j).copied().unwrap_or(0);
                if let Some(slot) = self.ts.get_mut(j - 1) {
                    *slot = v;
                }
                j += 1;
            }
            self.n = RING_MAX;
        }
        if let Some(slot) = self.ts.get_mut(self.n) {
            *slot = now_ms;
        }
        self.n += 1;
        self.n
    }
}

impl Default for Breaker {
    fn default() -> Self {
        Self::new()
    }
}

/// 一次退出之后该做什么（手册案例 16 `on_exit` 的无堆版本）。
///
/// * `max_per_minute == 0` 禁用熔断；否则窗口内次数 **> `max_per_minute`** ⇒ [`Action::MarkFailed`]
///   （`>` 不是 `>=`：恰好等于上限仍允许重启）。
/// * 否则按策略与结局决定；`tries` 是**本窗口内已重启次数**（调用方在 `MarkFailed`/成功稳定运行后清零）。
pub fn on_exit(u: &Unit, br: &mut Breaker, tries: u32, exit: Exit, now_ms: u64) -> Action {
    let in_window = br.record(now_ms);
    let tripped = if cfg!(feature = "fault-svc-breaker-never-trips") {
        false
    } else if cfg!(feature = "fault-svc-zero-max-trips") {
        in_window as u32 > u.max_per_minute
    } else {
        u.max_per_minute != 0 && in_window as u32 > u.max_per_minute
    };
    if tripped {
        return Action::MarkFailed;
    }
    let want = match (u.restart, exit) {
        (Restart::Always, _) => true,
        (Restart::OnFailure, Exit::Failed) => true,
        _ => false,
    };
    if !want {
        return Action::None;
    }
    match next_delay(tries, u.backoff()) {
        Some(d) => Action::RestartAfter(d),
        None => Action::None,
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod s1_boundary;
