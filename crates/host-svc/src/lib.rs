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
    dependency_order, need_slot, next_delay, parse_unit, OrderError, ParseErr, Restart, Unit,
    BACKOFF_MAX, EXEC_MAX, NAME_MAX, NEEDS_MAX, NEEDS_MAX_MAX, NEED_MAX, RING_MAX, WINDOW_MS,
    // **ADR-400**：定时任务（WP-7 §10.2）。与预算闸同一层。
    next_fire, parse_schedule, Schedule, SchedErr, MAX_EVERY_SECS,
    // **ADR-411**：资源预算闸（WP-7 §10.2）。监督者要在 `spawn` 之前调它。
    admit, Budget, OverBudget, Usage,
    // **ADR-439**：套接字激活的判定（ADR-405 已实现，本片接进监督者）。
    parse_activation, should_start, Activation,
};

// ---------------------------------------------------------------------------
// 启动计划：把 dependency_order 的裸下标数组变成调用方**真能消费**的形状
// （ADR-347 未决 2："needs 只是解析出来，没有调用方消费"）
// ---------------------------------------------------------------------------

/// 一次启动的**顺序**。构造时已经把未知依赖、重名、环全部拒掉，所以拿到 `Plan` 的
/// 调用方不需要再自己查一遍——这正是"可消费"与"排了个序"的区别。
///
/// ## 为什么放在 `host-svc` 而不是 `host-svc-unit`
/// `host-svc-unit` 的边界是"**无副作用**的解析与取值"：`dependency_order` 是纯图算法，
/// 归它。`Plan` 是**给监督者用的执行形状**（"下一个该启谁"），它属于监督这一侧；
/// 把它塞进解析层会让那个 crate 从"读一份单元文件"变成"半个调度器"，而拆分的初衷
/// （ADR-347：`.rodata` 尺寸）也经不起再长回去。
///
/// ## 不分配
/// 内部就是 `[usize; NEEDS_MAX_MAX]` + 长度，`Copy`。用户态 `no_std` 没有分配器，
/// 计划又必须在故障路径上可读（不 panic、不分配），所以这里连 `Vec` 都不用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    order: [usize; NEEDS_MAX_MAX],
    len: usize,
}

impl Plan {
    /// 按 `needs` 排一次启动顺序。错误原样透传 [`OrderError`]。
    ///
    /// 空输入 ⇒ 空计划（`Ok`），不是错误。
    pub fn of(units: &[Unit]) -> Result<Plan, OrderError> {
        let (order, len) = dependency_order(units)?;
        Ok(Plan { order, len })
    }

    /// 计划里的单元数。
    pub const fn len(&self) -> usize {
        self.len
    }

    /// 计划是否为空。
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 第 `i` 个启动的单元在**输入切片**里的下标；越界返回 `None`。
    ///
    /// 返回下标而不是 `&Unit`：`Plan` 不持有单元，调用方拿自己的切片去取，
    /// 这样计划不会因为单元被搬动而指向别人的内存。
    pub fn at(&self, i: usize) -> Option<usize> {
        if i >= self.len {
            return None;
        }
        self.order.get(i).copied()
    }

    /// 按启动顺序遍历下标。返回的是**定长数组的前 `len` 项**，不是迭代器——
    /// `no_std` 下不引 `Iterator` 也能让调用方写 `while let Some(...)`。
    pub fn order(&self) -> &[usize] {
        self.order.get(..self.len).unwrap_or(&[])
    }

    /// `name` 在计划里排第几个（0 起）；不在计划里返回 `None`。
    ///
    /// 用于"这个服务的前提都起了吗"这类判断；**比较的是单元名**，与 [`Unit::needs`] 同名口径。
    pub fn position_of(&self, units: &[Unit], name: &[u8]) -> Option<usize> {
        if name.is_empty() {
            return None;
        }
        let mut i = 0usize;
        while i < self.len {
            let j = self.order.get(i).copied().unwrap_or(usize::MAX);
            if let Some(u) = units.get(j) {
                if u.name() == name {
                    return Some(i);
                }
            }
            i += 1;
        }
        None
    }

    /// **下一个该启的**：计划里第一个尚未 `started` 的单元。全都起了返回 `None`。
    ///
    /// `started` 的下标与传入 [`Plan::of`] 的 `units` 切片一致，长度 [`NEEDS_MAX_MAX`]。
    ///
    /// 这是"消费"的落点：监督者每轮问一次，不必自己重排、也不必自己解析 `needs`。
    ///
    /// ## 这里**故意**不再查一遍依赖
    /// 第一版写了"还要再看它 `needs` 是否都已 `started`"，结果**变异测试抓到了它**：
    /// 把那层检查改成恒真，用例照样全绿——因为顺序本身已经保证"依赖一定排在依赖方之前"，
    /// 依赖没起时依赖方根本轮不到。那是**可证冗余**的死判据，留着只会让人以为
    /// "删了它就不安全"，从而在别处不敢动真正有效的那条（拓扑序）。
    /// 所以这里只按顺序取，依赖保证由 [`Plan::of`] 独任——一条判据只有一个主人。
    pub fn next_after(&self, started: &[bool; NEEDS_MAX_MAX]) -> Option<usize> {
        let mut i = 0usize;
        while i < self.len {
            let j = self.order.get(i).copied().unwrap_or(usize::MAX);
            if !started.get(j).copied().unwrap_or(true) {
                return Some(j);
            }
            i += 1;
        }
        None
    }
}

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
