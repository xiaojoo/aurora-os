//! Linux x86-64 标准信号（1..=32）的默认动作表（ADR-869）。
//!
//! 这是一个**纯策略**文件：不碰锁、不碰任务表、不发串口，也不含 `unsafe`。
//! `sched::signal` 与 `sched::user::deliver` 都从同一张表取默认动作，
//! 宿主 crate `host-sigdefault` 用 `#[path]` 直引这份源码，独立对账表项。
//!
//! 五类动作与 Linux `signal(7)` 的 Default Action 列一一对应：
//! - `Terminate`：终止任务（退出码 128 + 信号号）；
//! - `Core`：带核心转储语义的终止；本仓尚不写 core 文件，实际按终止执行并保留分类；
//! - `Ignore`：忽略；
//! - `Stop`：停止；ADR-876 起默认动作在 ring3 返回点停进 `Blocked(STOP_TOKEN)`；
//! - `Continue`：继续；ADR-876 起默认动作在 `raise` 清 Stop 位并唤醒停止态目标；
//!
//! 32 号在 Linux 上是实时信号区的起点（默认终止），本仓 `NSIG = 32` 一并收进表里；
//! 33 号以上返回 `None`，与 `signal::NSIG` 的边界一致。

/// Linux 信号的默认动作分类。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    /// 终止任务。
    Terminate,
    /// 终止并带核心转储语义（本仓暂不落 core 文件）。
    Core,
    /// 忽略。
    Ignore,
    /// 停止（ADR-876 已实施作业控制）。
    Stop,
    /// 继续（ADR-876 已实施作业控制）。
    Continue,
}

/// 信号号上限（含），与 `sched::signal::NSIG` 是同一口径的两份独立声明。
pub const NSIG: u32 = 32;

/// 不可捕获、不可忽略的两路信号。
pub const SIGKILL: u32 = 9;
pub const SIGSTOP: u32 = 19;

/// 返回 `signo` 的默认动作；0 或超过 `NSIG` 返回 `None`。
///
/// Linux x86-64 `signal(7)` 默认动作（1..=32）：
/// 1 HUP/2 INT/9 KILL/10 USR1/12 USR2/13 PIPE/14 ALRM/15 TERM/16 STKFLT/
/// 26 VTALRM/27 PROF/29 IO/30 PWR/32 实时区起点 → Terminate；
/// 3 QUIT/4 ILL/5 TRAP/6 ABRT/7 BUS/8 FPE/11 SEGV/24 XCPU/25 XFSZ/31 SYS → Core；
/// 17 CHLD/23 URG/28 WINCH → Ignore；
/// 19 STOP/20 TSTP/21 TTIN/22 TTOU → Stop；
/// 18 CONT → Continue。
pub fn default_action(signo: u32) -> Option<Action> {
    use Action::*;
    Some(match signo {
        1 | 2 | 9 | 10 | 12 | 13 | 14 | 15 | 16 | 26 | 27 | 29 | 30 | 32 => Terminate,
        3 | 4 | 5 | 6 | 7 | 8 | 11 | 24 | 25 | 31 => Core,
        17 | 23 | 28 => Ignore,
        19 | 20 | 21 | 22 => Stop,
        18 => Continue,
        _ => return None,
    })
}

/// `SIGKILL`(9) 与 `SIGSTOP`(19) 不可被捕获或忽略（Linux 口径）。
pub fn is_uncatchable(signo: u32) -> bool {
    signo == SIGKILL || signo == SIGSTOP
}

/// 默认终止动作的 shell 退出码：128 + 信号号。
pub fn exit_code(signo: u32) -> u32 {
    128 + signo
}