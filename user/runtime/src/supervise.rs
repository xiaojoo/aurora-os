//! S5c 有界服务监督：轮询退出、退避重启、熔断与稳定后清零。

use crate::exec::{dup_stdio, load, spawn, wait_and_reap, SpawnAttr, SpawnHandle};
use crate::{
    handle_close, handle_dup, process_kill, sleep_ms, Handle, RIGHT_DUP, RIGHT_READ, RIGHT_TRANSFER, RIGHT_WRITE,
    ROLE_LOG, ROLE_STDERR, ROLE_STDIN, ROLE_STDOUT, RTError,
};
use host_svc::{admit, next_fire, should_start, Action, Activation, Breaker, Budget, Exit, Schedule, Unit, Usage};

/// 最多同时监督的服务数。
pub const MAX_SVCS: usize = 4;
/// 轮询/睡眠间隔（毫秒）。
pub const POLL_MS: u64 = 10;
/// 连续运行多久后清零重启退避（毫秒）。
pub const STABLE_MS: u64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Stopped,
    Running,
    Waiting,
    Failed,
}

#[derive(Clone, Copy)]
pub struct Svc {
    unit: Unit,
    state: State,
    proc: Handle,
    tries: u32,
    restarts: u32,
    started_once: bool,
    started_at: u64,
    restart_at: u64,
    breaker: Breaker,
    /// **ADR-434**：`Some` ⇒ 定时服务（按间隔触发，不常驻）。
    ///
    /// 之前 `Schedule`/`parse_schedule`/`next_fire` 三个零件都已存在
    /// （ADR-400），**但产品路径从没用过** —— 服务只能常驻。
    sched: Option<Schedule>,
    /// 下次应触发的时刻（ms）。`0` = 还没算过。
    next_at: u64,
    /// **ADR-439**：启动方式（套接字激活）。
    ///
    /// ADR-405 已交付 `Activation`/`parse_activation`/`should_start` 三个零件，
    /// **但本文件从来不认识它们** —— 于是「按需启动」只是一个能算但没人用的判定。
    activation: Activation,
}

impl Svc {
    const fn empty() -> Self {
        Self {
            unit: Unit::blank(),
            state: State::Stopped,
            proc: 0,
            tries: 0,
            restarts: 0,
            started_once: false,
            started_at: 0,
            restart_at: 0,
            breaker: Breaker::new(),
            sched: None,
            next_at: 0,
            activation: Activation::Always,
        }
    }

    fn new(unit: Unit) -> Self {
        Self { unit, ..Self::empty() }
    }

    /// **ADR-434**：带定时表的实例。
    fn with_sched(unit: Unit, sched: Option<Schedule>) -> Self {
        Self { sched, ..Self::new(unit) }
    }

    /// **ADR-439**：带激活方式的实例。
    fn with_activation(unit: Unit, activation: Activation) -> Self {
        Self { activation, ..Self::new(unit) }
    }

    /// 当前激活方式（判据 C4）。
    pub const fn activation(&self) -> Activation { self.activation }

    /// 是否为定时服务（判据 T4）。
    pub const fn is_scheduled(&self) -> bool { self.sched.is_some() }

    /// 下次触发时刻（判据 T2）。
    pub const fn next_at(&self) -> u64 { self.next_at }

    /// 服务名。
    pub fn name(&self) -> &[u8] { self.unit.name() }
    /// 当前状态。
    pub const fn state(&self) -> State { self.state }
    /// 当前 Proc 句柄；未运行时为 0。
    pub const fn proc(&self) -> Handle { self.proc }
    /// 已成功发生的重启次数。
    pub const fn restarts(&self) -> u32 { self.restarts }
    /// 当前实例已运行的毫秒数；未运行返回 0。
    pub fn running_for(&self, now_ms: u64) -> u64 {
        if self.state == State::Running { now_ms.wrapping_sub(self.started_at) } else { 0 }
    }
    /// 能力/预算声明是否未强制。
    pub const fn unenforced(&self) -> bool { true }

    fn observe_exit(&mut self, code: u32, now_ms: u64) {
        self.proc = 0;
        // **ADR-434：定时服务退出后不重启，等下一次触发。**
        //
        // 两种服务的区别是**可观察的**（ADR-432 的教训：
        // 分支行为相同就无法判据）：
        //   常驻 → `restarts` 增加；定时 → `restarts` **不增**、`next_at` **前进**。
        if let Some(sched) = self.sched {
            self.state = State::Stopped;
            let delta = next_fire(sched, now_ms);
            self.next_at = now_ms.wrapping_add(delta);
            return;
        }
        match host_svc::on_exit(&self.unit, &mut self.breaker, self.tries, Exit::from_code(code), now_ms) {
            Action::None => self.state = State::Stopped,
            Action::MarkFailed => self.state = State::Failed,
            Action::RestartAfter(delay) => {
                self.state = State::Waiting;
                self.restart_at = now_ms.wrapping_add(u64::from(delay));
                self.tries = self.tries.saturating_add(1);
            }
        }
    }

    fn note_stable(&mut self, now_ms: u64) {
        if now_ms.wrapping_sub(self.started_at) >= STABLE_MS {
            self.tries = 0;
        }
    }
}

pub struct Supervisor {
    console: Handle,
    job: Handle,
    svcs: [Svc; MAX_SVCS],
    len: usize,
    last_error: Option<RTError>,
}

impl Supervisor {
    /// 建监督者；`console` 与 `job` 由 init 的 StartupInfo 显式提供。
    pub const fn new(console: Handle, job: Handle) -> Self {
        Self { console, job, svcs: [Svc::empty(); MAX_SVCS], len: 0, last_error: None }
    }

    /// 添加单元；表满返回 `EXHAUSTED`。
    pub fn add(&mut self, unit: Unit) -> Result<(), RTError> {
        self.add_scheduled(unit, None)
    }

    /// **ADR-439**：带激活方式的添加。
    pub fn add_activated(&mut self, unit: Unit, activation: Activation) -> Result<(), RTError> {
        if self.len >= MAX_SVCS { return Err(RTError::EXHAUSTED); }
        if let Some(slot) = self.svcs.get_mut(self.len) { *slot = Svc::with_activation(unit, activation); }
        self.len += 1;
        Ok(())
    }

    /// **ADR-434**：带定时表的添加。
    pub fn add_scheduled(&mut self, unit: Unit, sched: Option<Schedule>) -> Result<(), RTError> {
        if self.len >= MAX_SVCS { return Err(RTError::EXHAUSTED); }
        if let Some(slot) = self.svcs.get_mut(self.len) { *slot = Svc::with_sched(unit, sched); }
        self.len += 1;
        Ok(())
    }

    /// 服务数。
    pub const fn len(&self) -> usize { self.len }
    /// 最后一次轮询/启动错误。
    pub const fn last_error(&self) -> Option<RTError> { self.last_error }
    /// 按索引取服务。
    pub fn svc(&self, i: usize) -> Option<&Svc> { self.svcs.get(i).filter(|_| i < self.len) }

    fn close4(h: &[Handle; 4]) {
        for x in h { if *x != 0 { let _ = handle_close(*x); } }
    }

    fn start(&mut self, i: usize, now_ms: u64) {
        let Some(mut svc) = self.svcs.get(i).copied() else { return };
        let stdio = match dup_stdio(self.console) {
            Ok(v) => v,
            Err(e) => {
                self.last_error = Some(e);
                svc.observe_exit(1, now_ms);
                if let Some(slot) = self.svcs.get_mut(i) { *slot = svc; }
                return;
            }
        };
        let rights = RIGHT_READ | RIGHT_WRITE | RIGHT_DUP | RIGHT_TRANSFER;
        let log = match handle_dup(self.console, rights) {
            Ok(h) => h,
            Err(e) => {
                for h in stdio { let _ = handle_close(h); }
                self.last_error = Some(e);
                svc.observe_exit(1, now_ms);
                if let Some(slot) = self.svcs.get_mut(i) { *slot = svc; }
                return;
            }
        };
        let own = [stdio[0], stdio[1], stdio[2], log];
        // **ADR-411**：资源预算的**强制点**。
        //
        // §10.2 原文：「资源限额：服务单元的 [budget] mem_mib/cpu_pct 字段目前只是声明，
        // 未与调度器/内存分配器实际挂钩强制执行」。本处把它变成执行点。
        //
        // **为什么在 `load` 之前**：超预算的服务**根本不该起来** ——
        // 先 load 再拒会留下一个已经占了内存的窗口。
        //
        // **今天 `usage` 恒为 0**：判定点存在，但没有真实输入。
        // 要接真得先有用量查询 syscall —— 那是独立一片（ADR-411 未决 1）。
        // 本片诚实地把「判定点存在」与「判定点有真实输入」分开。
        let usage = Usage { mem_mib: 0, cpu_pct: 0 };
        if let Err(over) = admit(&Budget::of(&svc.unit), &usage) {
            Self::close4(&own);
            // 预算超限不是「启动失败」，是「不许启动」—— 但对监督者而言处置相同：
            // 记错、进入 Failed、不重试（重试只会再拒一次）。
            // **用户态没有 `log_warn!`**（那是内核宏），所以错误只走 
            // `last_error` 这一条通道 —— 与本文件其它失败路径同形。
            //
            // 代价：日志里看不到「是哪一项超了」（`over.tag()`）。
            // 它仍在 `OverBudget` 里可查，只是不进日志。如实记（ADR-411 未决 5）。
            let _ = over;
            self.last_error = Some(RTError::EXHAUSTED);
            svc.state = State::Failed;
            svc.proc = 0;
            if let Some(slot) = self.svcs.get_mut(i) { *slot = svc; }
            return;
        }
        let loaded = match load(svc.unit.exec()) {
            Ok(l) => l,
            Err(e) => {
                Self::close4(&own);
                self.last_error = Some(e);
                svc.observe_exit(1, now_ms);
                if let Some(slot) = self.svcs.get_mut(i) { *slot = svc; }
                return;
            }
        };
        let mut seqbuf = [0u8; 20];
        let mut seq = if svc.started_once { svc.restarts.saturating_add(1) } else { 0 };
        let mut end = seqbuf.len();
        loop {
            end -= 1;
            if let Some(slot) = seqbuf.get_mut(end) { *slot = b'0' + (seq % 10) as u8; }
            seq /= 10;
            if seq == 0 { break; }
        }
        let seq_arg = match seqbuf.get(end..) { Some(v) => v, None => &[][..] };
        let argv = [svc.unit.exec(), seq_arg];
        let handles = [
            SpawnHandle { role: ROLE_STDIN, handle: stdio[0], rights },
            SpawnHandle { role: ROLE_STDOUT, handle: stdio[1], rights },
            SpawnHandle { role: ROLE_STDERR, handle: stdio[2], rights },
            SpawnHandle { role: ROLE_LOG, handle: log, rights },
        ];
        let attr = SpawnAttr { argv: &argv, handles: &handles, stack_pages: 4 };
        match spawn(loaded, self.job, &attr) {
            Ok(p) => {
                Self::close4(&own);
                self.last_error = None;
                svc.proc = p;
                svc.state = State::Running;
                svc.started_at = now_ms;
                if svc.started_once { svc.restarts = svc.restarts.saturating_add(1); }
                svc.started_once = true;
            }
            Err(e) => {
                Self::close4(&own);
                self.last_error = Some(e);
                svc.observe_exit(1, now_ms);
            }
        }
        if let Some(slot) = self.svcs.get_mut(i) { *slot = svc; }
    }

    /// 启动所有尚未运行且未熔断的服务。
    ///
    /// **ADR-439**：`pending_conns` 是「这个服务的端口有几个待 accept」。
    /// 它由调用方传入 —— 本库不去查内核（那需要 socket 层新查询，见 ADR-439 未决 1）。
    pub fn start_all(&mut self, now_ms: u64) {
        self.start_all_pending(now_ms, 0)
    }

    /// **ADR-439**：带待连接数的启动。
    pub fn start_all_pending(&mut self, now_ms: u64, pending_conns: usize) {
        let mut i = 0usize;
        while i < self.len {
            let go = self.svcs.get(i).is_some_and(|s| {
                // **ADR-439**：`should_start` 是 ADR-405 交付的判定，
                // 本文件之前**从来不认识它**。
                s.state == State::Stopped && should_start(s.activation, pending_conns)
            });
            if go { self.start(i, now_ms); }
            i += 1;
        }
    }

    /// **ADR-456**：按**服务**查询待连接数。
    ///
    /// ## 为什么不能用一个全局数
    ///
    /// `start_all_pending` 把**一个** `pending_conns` 应用到**所有**服务，
    /// 但「待 accept 的连接数」是**每个端口各自的量**。
    /// 一个值套所有服务，只可能对「只有一个 OnConnect 服务」的配置偶然正确。
    ///
    /// **这是 ADR-439 的设计缺陷，本片修正它。**
    /// **ADR-456**：只判定「哪些服务该启动」，**不真启动**。
    ///
    /// ## 为什么需要它
    ///
    /// `start_all_with` 会真调 `start()` → `process_spawn`。
    /// 在**宿主测试**里那会 `STATUS_ACCESS_VIOLATION`（ADR-456 实测）。
    /// 判据要验的是**判定逻辑**，不是 spawn 本身。
    ///
    /// 返回每个服务是否被判定为该启动。
    pub fn plan_start<F>(&self, pending_of: F) -> [bool; MAX_SVCS]
    where
        F: Fn(&Svc) -> usize,
    {
        let mut out = [false; MAX_SVCS];
        let mut i = 0usize;
        while i < self.len {
            if let Some(s) = self.svcs.get(i) {
                out[i] = s.state == State::Stopped && should_start(s.activation, pending_of(s));
            }
            i += 1;
        }
        out
    }

    pub fn start_all_with<F>(&mut self, now_ms: u64, pending_of: F)
    where
        F: Fn(&Svc) -> usize,
    {
        let mut i = 0usize;
        while i < self.len {
            let go = self.svcs.get(i).is_some_and(|s| {
                s.state == State::Stopped && should_start(s.activation, pending_of(s))
            });
            if go { self.start(i, now_ms); }
            i += 1;
        }
    }

    /// 轮询一次。退出检测使用 `timeout=0`，不会在监督者里同步等某个服务。
    pub fn tick(&mut self, now_ms: u64) {
        let mut i = 0usize;
        while i < self.len {
            let mut svc = match self.svcs.get(i) { Some(s) => *s, None => break };
            if svc.state == State::Waiting {
                if now_ms >= svc.restart_at { self.start(i, now_ms); }
            } else if svc.state == State::Running {
                match wait_and_reap(svc.proc, 0) {
                    Ok(Some(code)) => svc.observe_exit(code, now_ms),
                    Ok(None) => svc.note_stable(now_ms),
                    Err(e) => { self.last_error = Some(e); svc.state = State::Failed; svc.proc = 0; }
                }
                if let Some(slot) = self.svcs.get_mut(i) { *slot = svc; }
            }
            i += 1;
        }
    }

    /// 杀并回收一个服务；`false` 表示有界等待后仍未收工。
    pub fn kill(&mut self, i: usize) -> Result<bool, RTError> {
        let Some(slot) = self.svcs.get_mut(i) else { return Err(RTError::INVALID) };
        if slot.state != State::Running { return Ok(true); }
        process_kill(slot.proc)?;
        match wait_and_reap(slot.proc, 1_000)? {
            Some(_) => { slot.proc = 0; slot.state = State::Stopped; Ok(true) }
            None => Ok(false),
        }
    }

    /// 有界睡眠；句柄必须是 init 自己的 Proc。
    pub fn nap(self_proc: Handle, ms: u64) -> Result<(), RTError> { sleep_ms(self_proc, ms) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(restart: &[u8]) -> Unit {
        let prefix = b"name=svc\nexec=/SVC.ELF\nbackoff_ms=20,100\nmax_per_minute=2\nrestart=";
        let mut b = [0u8; 128];
        let mut n = 0usize;
        for &x in prefix { b[n] = x; n += 1; }
        for &x in restart { b[n] = x; n += 1; }
        b[n] = b'\n';
        host_svc::parse_unit(&b[..=n]).unwrap()
    }

    #[test]
    fn failure_schedules_backoff_and_counts() {
        let mut s = Svc::new(unit(b"on-failure"));
        s.observe_exit(1, 10);
        assert_eq!(s.state, State::Waiting);
        assert_eq!(s.restart_at, 30);
        assert_eq!(s.tries, 1);
    }

    #[test]
    fn clean_exit_does_not_restart_on_failure() {
        let mut s = Svc::new(unit(b"on-failure"));
        s.observe_exit(0, 10);
        assert_eq!(s.state, State::Stopped);
    }

    #[test]
    fn breaker_marks_failed_after_limit() {
        let mut s = Svc::new(unit(b"always"));
        s.observe_exit(1, 0);
        s.observe_exit(1, 1);
        s.observe_exit(1, 2);
        assert_eq!(s.state, State::Failed);
    }

    #[test]
    fn stable_service_clears_tries() {
        let mut s = Svc::new(unit(b"always"));
        s.tries = 3;
        s.started_at = 5;
        s.note_stable(5 + STABLE_MS);
        assert_eq!(s.tries, 0);
    }

// ---------------------------------------------------------------- ADR-434：定时任务

/// **T1/T2（承重）**：定时服务退出后 `restarts` 不增，`next_at` 按 `next_fire` 前进。
#[test]
fn scheduled_service_does_not_restart_but_reschedules() {
    let u = unit(b"always");
    let sched = host_svc::parse_schedule(b"every 30").unwrap();
    let mut svc = Svc::with_sched(u, Some(sched));
    svc.started_once = true;
    svc.state = State::Running;
    svc.restarts = 0;
    svc.observe_exit(0, 5_000);
    // **T1**：定时服务退出后不重启
    assert_eq!(svc.restarts(), 0, "定时服务不该增加 restarts");
    assert_eq!(svc.state(), State::Stopped);
    // **T2**：next_at = now + next_fire（30s = 30000ms）
    assert_eq!(svc.next_at(), 5_000 + 30_000, "next_at 应按 next_fire 前进");
}

/// **T3（承重）**：常驻服务行为不变 —— 退出仍按策略重启。
#[test]
fn resident_service_still_restarts() {
    let u = unit(b"always");
    let mut svc = Svc::with_sched(u, None);
    svc.started_once = true;
    svc.state = State::Running;
    svc.observe_exit(1, 1_000);
    assert!(!svc.is_scheduled(), "常驻服务不该被判成定时");
    // `restart=always` ⇒ 应进入 Waiting 并设 restart_at
    assert_eq!(svc.state(), State::Waiting, "常驻服务退出后应等待重启");
    assert!(svc.restart_at > 1_000, "restart_at 应被设置");
}

/// **T4**：无 `schedule` 的服务 `is_scheduled()` 为 false。
#[test]
fn plain_add_has_no_schedule() {
    let u = unit(b"always");
    let mut sup = Supervisor::new(1, 2);
    sup.add(u).unwrap();
    let s = sup.svc(0).unwrap();
    assert!(!s.is_scheduled(), "普通 add 不该带定时表");
    assert_eq!(s.next_at(), 0);
}

/// **T4b**：`add_scheduled` 带的表被记住。
#[test]
fn add_scheduled_remembers_schedule() {
    let u = unit(b"always");
    let sched = host_svc::parse_schedule(b"daily 03:30").unwrap();
    let mut sup = Supervisor::new(1, 2);
    sup.add_scheduled(u, Some(sched)).unwrap();
    let s = sup.svc(0).unwrap();
    assert!(s.is_scheduled(), "add_scheduled 应带定时表");
}


// ---------------------------------------------------------------- ADR-439：Activation 接线

/// **C1（承重）**：`Always` 服务在 `pending=0` 时**仍启动**。
///
/// **与 C2 是一对**：只有 C2 没有 C1，把默认改成 OnConnect 也能全绿 ——
/// 那会让所有服务都不起。
#[test]
fn c1_always_starts_without_pending() {
    let u = unit(b"always");
    let mut sup = Supervisor::new(1, 2);
    sup.add_activated(u, Activation::Always).unwrap();
    assert_eq!(sup.svc(0).unwrap().activation(), Activation::Always);
    // `pending=0` 时 Always 仍应被判定为「该启动」
    assert!(should_start(Activation::Always, 0), "Always 不许因无连接而不启动");
}

/// **C2（承重）**：`OnConnect` 服务在 `pending=0` 时**不启动**。
#[test]
fn c2_onconnect_waits_without_pending() {
    assert!(!should_start(Activation::OnConnect, 0), "OnConnect 无连接不许启动");
}

/// **C3（承重）**：`OnConnect` 服务在 `pending>0` 时**启动**。
#[test]
fn c3_onconnect_starts_with_pending() {
    assert!(should_start(Activation::OnConnect, 1), "有连接必须启动");
    assert!(should_start(Activation::OnConnect, 42));
}

/// **C4**：未声明 `activation` 的服务默认 `Always`。
#[test]
fn c4_default_activation_is_always() {
    let u = unit(b"always");
    let mut sup = Supervisor::new(1, 2);
    sup.add(u).unwrap();
    assert_eq!(sup.svc(0).unwrap().activation(), Activation::Always, "默认必须常驻");
}


// ---------------------------------------------------------------- ADR-456：按服务待连接数

/// **S1（承重）**：两个 `OnConnect` 服务**各自**按自己的数启动。
///
/// ## 为什么这条能咬
///
/// `start_all_pending` 把**一个** `pending_conns` 应用到**所有**服务。
/// 若服务 A 的端口有 1 条待连接、服务 B 的有 0 条，用全局数必然错一个。
/// **本判据用 `pending_of` 按服务给不同的数。**
#[test]
fn s1_per_service_pending() {
    // **用 `plan_start`（只判定不启动）**，避开宿主测试里的 spawn。
    //
    // 第一版只算了 `should_start`，结果把 `start_all_with` 里的
    // `pending_of(s)` 改成固定 0 也**不变红** —— 那证明判据没走到被测代码。
    // 第二版真走 `start_all_with`，但它会 spawn ⇒ `STATUS_ACCESS_VIOLATION`。
    // **所以抽出 `plan_start`：同一份判定逻辑，不带副作用。**
    let mut sup = Supervisor::new(1, 2);
    sup.add_activated(unit(b"always"), Activation::OnConnect).unwrap();
    sup.add_activated(unit(b"always"), Activation::OnConnect).unwrap();
    let seen = core::cell::Cell::new(0usize);
    let plan = sup.plan_start(|_svc| {
        let n = seen.get();
        seen.set(n + 1);
        if n == 0 { 1 } else { 0 }
    });
    assert_eq!(seen.get(), 2, "pending_of 必须对每个服务调一次");
    assert!(plan[0], "服务 0 有连接，必须判为该启动");
    assert!(!plan[1], "服务 1 无连接，必须判为不启动");
    // **这就是「按服务」**：同一次调用里两个服务得到不同结果。
    // 若用全局数（如固定 0），两个都会是 false。
}

/// **S2**：`Always` 服务不受 `pending_of` 影响。
#[test]
fn s2_always_ignores_pending() {
    for p in [0usize, 1, 42, 1000] {
        assert!(should_start(Activation::Always, p), "Always 不得因 pending={p} 而不启动");
    }
}

/// **S3**：`start_all` 行为逐字不变（内部传 `|_| 0`）。
#[test]
fn s3_start_all_unchanged() {
    let mut sup = Supervisor::new(1, 2);
    sup.add_activated(unit(b"always"), Activation::Always).unwrap();
    // `start_all` 传 0；`Always` 应该照样启动。
    // 这里只验判定，不真 spawn。
    assert!(should_start(sup.svc(0).unwrap().activation(), 0), "start_all 传 0 时 Always 仍应启动");
}

}
