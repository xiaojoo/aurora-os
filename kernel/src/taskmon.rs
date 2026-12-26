//! 任务监视数据接口（ADR-829）—— AUI 任务监视器的唯一内核数据源。
//!
//! ## 边界与形状
//!
//! - **零堆、零锁、零 unsafe、不新增 syscall 号**：只读聚合 `sched` / `memory` / `time` /
//!   `arch::cpu` 已有的只读快照，外加一个受保护动作（`kill_task` → 既有
//!   `sched::terminate_task`）。跨拍状态（CPU 占比环比）不在这里保存，由 AUI 侧用
//!   `(gidx, tid)` 匹配上一拍计算——内核只给单调累计的 `cpu_cycles`，便于宿主机单测。
//! - **名称是规则合成的**，不冒充真实映像名：内核没有进程名表（`ProcInfo` 只有
//!   pid/gen/threads/job）。规则见 `make_row`：`boot` / `idle-<cpu>` / `proc-<pid>` /
//!   `kworker-<cpu>` / `kthread-<cpu>`。
//! - **行上限 [`TASKMON_ROWS`]**：活跃任务超过上限时只返回前 N 行，`SysSnapshot` 的
//!   `tasks_total/running/runnable/blocked` 仍是全量计数（调用方据它判截断）。
//! - **保护规则**：[`kill_task`] 拒绝越界、Free、boot 槽 0、idle、resident（`TF_PROTECTED`）
//!   与任一 CPU 的当前任务（`TF_CURRENT` → `Busy`）。

use crate::arch::x86_64::cpu;
use crate::mm;
use crate::sched::{self, TaskState};

/// 单次快照最多返回的任务行数（不是 `MAX_` 前缀，不进容量基线扫描）。
pub const TASKMON_ROWS: usize = 64;
/// 任务名最大字节数（当前名称全是 ASCII，`name_len == 实际字节数`）。
pub const TASKMON_NAME: usize = 20;

/// `TaskRow::state`：空闲槽（快照里不会出现，保留编码与 `TaskState` 对齐）。
pub const TS_FREE: u8 = 0;
/// `TaskRow::state`：就绪（Runnable）。
pub const TS_RUNNABLE: u8 = 1;
/// `TaskRow::state`：正在某个 CPU 上运行。
pub const TS_RUNNING: u8 = 2;
/// `TaskRow::state`：阻塞在等待队列。
pub const TS_BLOCKED: u8 = 3;
/// `TaskRow::state`：已结束、等回收。
pub const TS_DONE: u8 = 4;

/// `TaskRow::kind`：内核任务。
pub const TK_KERNEL: u8 = 0;
/// `TaskRow::kind`：用户态任务（有进程归属）。
pub const TK_USER: u8 = 1;

/// `TaskRow::flags`：常驻内核任务（启动/空闲上下文、AP 工人）。
pub const TF_RESIDENT: u8 = 0x01;
/// `TaskRow::flags`：受保护，`kill_task` 拒绝（boot 槽 0 / idle / resident）。
pub const TF_PROTECTED: u8 = 0x02;
/// `TaskRow::flags`：当前在某个 CPU 上运行（`kill_task` 返回 `Busy`）。
pub const TF_CURRENT: u8 = 0x04;
/// `TaskRow::flags`：该 CPU 的 idle 任务。
pub const TF_IDLE: u8 = 0x08;

/// 一条任务快照行（定长、可 Copy）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskRow {
    /// 全局任务下标（`0..MAX_TASKS_TOTAL`）。
    pub gidx: u16,
    /// `Task::id`（槽位复用时判「同一住户」）。
    pub tid: u32,
    /// 所属进程槽号；内核任务 = `proc::NO_PROC`。
    pub pid: u16,
    /// 父进程号（ADR-837）；内核任务/无父 = `proc::NO_PROC`。
    pub ppid: u16,
    /// 所属 CPU 队列号。
    pub cpu: u8,
    /// `TS_*`。
    pub state: u8,
    /// `TK_*`。
    pub kind: u8,
    /// `TF_*` 位掩码。
    pub flags: u8,
    /// 名称字节数。
    pub name_len: u8,
    /// 规则合成的任务名（ASCII，零填充）。
    pub name: [u8; TASKMON_NAME],
    /// 同一 pid 的活任务数（内核任务 = 1）。
    pub threads: u16,
    /// 用户任务 = AS 映射页数；内核任务 = 内核栈页数（`(hi - lo) / PAGE`）。
    pub mem_pages: u32,
    /// 累计占用 CPU 的 TSC 周期（`sched::task_cpu_cycles`，单调不降）。
    pub cpu_cycles: u64,
    /// 换入次数（`sched::runs_of`）。
    pub runs: u64,
}

/// 空行占位（`[TASKMON_ROW_EMPTY; TASKMON_ROWS]` 用）。
pub const TASKMON_ROW_EMPTY: TaskRow = TaskRow {
    gidx: 0,
    tid: 0,
    pid: 0,
    ppid: crate::proc::NO_PROC,
    cpu: 0,
    state: 0,
    kind: 0,
    flags: 0,
    name_len: 0,
    name: [0u8; TASKMON_NAME],
    threads: 0,
    mem_pages: 0,
    cpu_cycles: 0,
    runs: 0,
};

/// 一次采样的全局指标（与 [`snapshot`] 同时填）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SysSnapshot {
    /// 采样时刻 TSC（AUI 用它做 CPU 占比环比分母）。
    pub tsc: u64,
    /// 开机毫秒数（`clock::uptime_micros()/1000`；未标定 = 0）。
    pub uptime_ms: u64,
    /// 在线 CPU 数（`cpu::online_count()`）。
    pub cores: u8,
    /// 物理帧总量（`mm::total_frames()`）。
    pub mem_total_pages: u64,
    /// 物理帧空闲量（`mm::free_frames()`）。
    pub mem_free_pages: u64,
    /// 活任务数（state != Free，含 Done）。
    pub tasks_total: u16,
    /// `state == Running` 的任务数。
    pub tasks_running: u16,
    /// `state == Runnable` 的任务数。
    pub tasks_runnable: u16,
    /// `state == Blocked(_)` 的任务数。
    pub tasks_blocked: u16,
}

/// [`kill_task`] 的拒绝原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskmonError {
    /// `gidx >= MAX_TASKS_TOTAL`。
    BadIndex,
    /// 目标槽是 Free（或 `terminate_task` 拒绝）。
    NotRunning,
    /// boot 槽 0 / idle / resident。
    Protected,
    /// 当前在某个 CPU 上运行。
    Busy,
}

struct NameBuf {
    b: [u8; TASKMON_NAME],
    n: usize,
}

impl NameBuf {
    const fn new() -> Self {
        Self {
            b: [0u8; TASKMON_NAME],
            n: 0,
        }
    }

    fn push(&mut self, s: &str) {
        for &c in s.as_bytes() {
            if self.n < TASKMON_NAME {
                self.b[self.n] = c;
                self.n += 1;
            }
        }
    }

    fn push_u32(&mut self, mut v: u32) {
        let mut tmp = [0u8; 10];
        let mut k = 10usize;
        loop {
            k -= 1;
            tmp[k] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        for &c in &tmp[k..] {
            if self.n < TASKMON_NAME {
                self.b[self.n] = c;
                self.n += 1;
            }
        }
    }
}

/// 全局任务下标属于哪个 CPU（与 `sched` 内部 `cpu_of` 同一公式；后者是 `pub const fn`，
/// 不在这道门禁的 `pub fn` 口径内，故在此按 `MAX_TASKS` 直接拆下标）。
fn cpu_of_task(i: usize) -> usize {
    i / sched::MAX_TASKS
}

/// 全局任务下标在本 CPU 队列里的位置（同 [`cpu_of_task`]）。
fn slot_of_task(i: usize) -> usize {
    i % sched::MAX_TASKS
}

fn cpu_is_idle(i: usize) -> bool {
    for c in 0..cpu::MAX_CPUS {
        if sched::idle_of(c) == i {
            return true;
        }
    }
    false
}

fn cpu_is_current(i: usize) -> bool {
    for c in 0..cpu::MAX_CPUS {
        if sched::current_of(c) == i {
            return true;
        }
    }
    false
}

fn make_row(i: usize, now_tsc: u64) -> TaskRow {
    use crate::sched::TaskState as S;
    let st = sched::state_of(i);
    let code = match st {
        S::Free => TS_FREE,
        S::Runnable => TS_RUNNABLE,
        S::Running => TS_RUNNING,
        S::Blocked(_) => TS_BLOCKED,
        S::Done => TS_DONE,
    };
    let cpu_idx = cpu_of_task(i);
    let slot = slot_of_task(i);
    let user = sched::is_user(i);
    let resident = sched::is_resident(i);
    let idle = cpu_is_idle(i);
    let current = cpu_is_current(i);
    let protected = slot == 0 || idle || resident;
    let mut flags = 0u8;
    if resident {
        flags |= TF_RESIDENT;
    }
    if protected {
        flags |= TF_PROTECTED;
    }
    if current {
        flags |= TF_CURRENT;
    }
    if idle {
        flags |= TF_IDLE;
    }
    let pid = sched::proc_id_of(i);
    let ppid = if user && pid != crate::proc::NO_PROC {
        crate::proc::proc_info(pid as usize)
            .map(|p| p.parent_pid)
            .unwrap_or(crate::proc::NO_PROC)
    } else {
        crate::proc::NO_PROC
    };
    let name_len;
    let name;
    {
        let mut nb = NameBuf::new();
        if slot == 0 {
            nb.push("boot");
        } else if idle {
            nb.push("idle-");
            nb.push_u32(cpu_idx as u32);
        } else if user {
            nb.push("proc-");
            nb.push_u32(pid as u32);
        } else if resident {
            nb.push("kworker-");
            nb.push_u32(cpu_idx as u32);
        } else {
            nb.push("kthread-");
            nb.push_u32(cpu_idx as u32);
        }
        name = nb.b;
        name_len = nb.n as u8;
    }
    let mem_pages = if user {
        let as_slot = sched::aspace_of(i);
        if as_slot == sched::NO_ASPACE {
            0
        } else {
            mm::aspace_mapped_pages(as_slot).unwrap_or(0)
        }
    } else {
        match sched::stack_bounds(i) {
            Some((lo, hi, _)) if hi > lo => ((hi - lo) / mm::PAGE as u64).min(u32::MAX as u64) as u32,
            _ => 0,
        }
    };
    TaskRow {
        gidx: i.min(u16::MAX as usize) as u16,
        tid: sched::id_of(i),
        pid,
        ppid,
        cpu: cpu_idx.min(u8::MAX as usize) as u8,
        state: code,
        kind: if user { TK_USER } else { TK_KERNEL },
        flags,
        name_len,
        name,
        threads: 1,
        mem_pages,
        cpu_cycles: sched::task_cpu_cycles(i, now_tsc),
        runs: sched::runs_of(i),
    }
}

/// 采一次样：按 gidx 升序把活任务（`state != Free`）填进 `out[..cap]`，返回行数
/// （`cap = min(out.len(), TASKMON_ROWS)`）；同时填 `sys`（全量计数与全局指标）。
///
/// 只读快照：不取 RUNQ/VMM 之外的锁（用户任务行读 AS 页数时由 `mm::aspace_mapped_pages`
/// 取一次 VMM，与 `cmd_ps` 同形），不分配、不写任何内核状态。
pub fn snapshot(out: &mut [TaskRow], sys: &mut SysSnapshot) -> usize {
    let tsc = crate::tsc::now();
    sys.tsc = tsc;
    sys.uptime_ms = crate::clock::uptime_micros().map(|us| us / 1000).unwrap_or(0);
    sys.cores = cpu::online_count().min(u8::MAX as usize) as u8;
    sys.mem_total_pages = mm::total_frames() as u64;
    sys.mem_free_pages = mm::free_frames() as u64;
    sys.tasks_total = 0;
    sys.tasks_running = 0;
    sys.tasks_runnable = 0;
    sys.tasks_blocked = 0;

    let cap = out.len().min(TASKMON_ROWS);
    let mut n = 0usize;
    let mut i = 0usize;
    while i < sched::MAX_TASKS_TOTAL {
        let st = sched::state_of(i);
        if !matches!(st, TaskState::Free) {
            sys.tasks_total = sys.tasks_total.saturating_add(1);
            match st {
                TaskState::Running => sys.tasks_running = sys.tasks_running.saturating_add(1),
                TaskState::Runnable => sys.tasks_runnable = sys.tasks_runnable.saturating_add(1),
                TaskState::Blocked(_) => sys.tasks_blocked = sys.tasks_blocked.saturating_add(1),
                _ => {}
            }
            if n < cap {
                out[n] = make_row(i, tsc);
                n += 1;
            }
        }
        i += 1;
    }
    // 线程数补全：用户进程行数同一 pid 的活任务数（只对已收集的行，避免全表 O(n²)）。
    let mut r = 0usize;
    while r < n {
        if out[r].kind == TK_USER && out[r].pid != crate::proc::NO_PROC {
            let pid = out[r].pid;
            let mut c = 0u16;
            let mut j = 0usize;
            while j < sched::MAX_TASKS_TOTAL {
                if sched::proc_id_of(j) == pid && !matches!(sched::state_of(j), TaskState::Free) {
                    c = c.saturating_add(1);
                }
                j += 1;
            }
            out[r].threads = c.max(1);
        }
        r += 1;
    }
    n
}

/// 结束一个任务。保护/当前/非活/越界全部拒绝（见 [`TaskmonError`]）；
/// 成功走既有 `sched::terminate_task(gidx)`（不新增调度语义，不直接改任务槽）。
pub fn kill_task(gidx: u16) -> Result<(), TaskmonError> {
    let i = gidx as usize;
    if i >= sched::MAX_TASKS_TOTAL {
        return Err(TaskmonError::BadIndex);
    }
    if matches!(sched::state_of(i), TaskState::Free) {
        return Err(TaskmonError::NotRunning);
    }
    if slot_of_task(i) == 0 || cpu_is_idle(i) || sched::is_resident(i) {
        return Err(TaskmonError::Protected);
    }
    if cpu_is_current(i) {
        return Err(TaskmonError::Busy);
    }
    if sched::terminate_task(i) {
        Ok(())
    } else {
        Err(TaskmonError::NotRunning)
    }
}

// ---------------------------------------------------------------------------
// ADR-839：性能快照（每核累计忙碌周期 + 内存页账本；根卷与网络由 integration 桥接填）
// ---------------------------------------------------------------------------

/// 每核忙碌周期数组长度（= `arch::x86_64::cpu::MAX_CPUS` = AUI `MON_CORES`）。
pub const PERFMON_CORES: usize = cpu::MAX_CPUS;

/// 一次性能采样的内核侧纯数据快照。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerfSnapshot {
    /// 采样 TSC。
    pub tsc: u64,
    /// 开机毫秒数。
    pub uptime_ms: u64,
    /// 在线 CPU 数。
    pub cores: u8,
    /// 每核累计 TSC 忙碌周期（只计非 idle 任务，单调不降）。
    pub core_busy: [u64; PERFMON_CORES],
    /// 物理帧总量。
    pub mem_total_pages: u64,
    /// 物理帧空闲量。
    pub mem_free_pages: u64,
}

/// 全零性能快照。
pub const PERFMON_SNAPSHOT_EMPTY: PerfSnapshot = PerfSnapshot {
    tsc: 0,
    uptime_ms: 0,
    cores: 0,
    core_busy: [0u64; PERFMON_CORES],
    mem_total_pages: 0,
    mem_free_pages: 0,
};

/// 采一次性能快照：每核累计忙碌周期由所有非 idle 活任务的 `task_cpu_cycles` 求和，
/// 跨拍差分与百分比换算留给调用方（内核不保存跨拍状态）。只读、零锁、零堆。
pub fn snapshot_perf(out: &mut PerfSnapshot) {
    let tsc = crate::tsc::now();
    out.tsc = tsc;
    out.uptime_ms = crate::clock::uptime_micros().map(|us| us / 1000).unwrap_or(0);
    out.cores = cpu::online_count().min(u8::MAX as usize) as u8;
    out.core_busy = [0u64; PERFMON_CORES];
    out.mem_total_pages = mm::total_frames() as u64;
    out.mem_free_pages = mm::free_frames() as u64;
    let mut i = 0usize;
    while i < sched::MAX_TASKS_TOTAL {
        if !matches!(sched::state_of(i), TaskState::Free) && !cpu_is_idle(i) {
            let c = cpu_of_task(i);
            if c < PERFMON_CORES {
                out.core_busy[c] = out
                    .core_busy[c]
                    .saturating_add(sched::task_cpu_cycles(i, tsc));
            }
        }
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// ADR-840：30 天历史落盘格式（纯数据层；/w/HISTORY.DAT 的读写由 integration 负责）
// ---------------------------------------------------------------------------

/// 历史保留天数（= AUI `MON_DAYS`）。
pub const HISTORY_DAYS: usize = 30;
/// 单条日记录字节数。
pub const HISTORY_RECORD_BYTES: usize = 12;
/// 文件头字节数。
pub const HISTORY_HEADER_BYTES: usize = 8;
/// `/w/HISTORY.DAT` 固定文件大小。
pub const HISTORY_FILE_BYTES: usize = HISTORY_HEADER_BYTES + HISTORY_DAYS * HISTORY_RECORD_BYTES;

/// 一条日记录（加权平均，`day == 0` 表示空槽）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    /// 会话日序号（1..=65535；0 = 空槽）。
    pub day: u16,
    /// 当日平均 CPU%（四舍五入）。
    pub cpu_pct: u8,
    /// 当日平均内存占用%。
    pub mem_pct: u8,
    /// 当日平均根卷占用%。
    pub disk_pct: u8,
    /// 当日平均任务数。
    pub tasks: u16,
    /// 已累计样本数（饱和到 `u32::MAX`）。
    pub samples: u32,
}

/// 空日记录。
pub const HISTORY_ROW_EMPTY: HistoryRow = HistoryRow {
    day: 0,
    cpu_pct: 0,
    mem_pct: 0,
    disk_pct: 0,
    tasks: 0,
    samples: 0,
};

/// 30 天历史表（按 `day` 升序，前 `len` 条有效）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryTable {
    /// 固定 30 格。
    pub rows: [HistoryRow; HISTORY_DAYS],
    /// 有效行数（0..=30，旧→新）。
    pub len: u8,
}

/// 空历史表。
pub const HISTORY_TABLE_EMPTY: HistoryTable = HistoryTable {
    rows: [HISTORY_ROW_EMPTY; HISTORY_DAYS],
    len: 0,
};

fn put_u16_le(dst: &mut [u8], off: usize, v: u16) {
    dst[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32_le(dst: &mut [u8], off: usize, v: u32) {
    dst[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn get_u16_le(src: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([src[off], src[off + 1]])
}

fn get_u32_le(src: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]])
}

/// 加权平均更新：`old_avg * n + v` 除以 `n + 1`，`n` 饱和时退化为等权增量。
fn blend_avg(old: u8, v: u8, n: u32) -> u8 {
    if n == 0 {
        return v;
    }
    if n == u32::MAX {
        // 样本数已饱和：保持当前均值，不再做会溢出的分母运算。
        return old.min(100);
    }
    let sum = u64::from(old) * u64::from(n) + u64::from(v);
    let den = u64::from(n) + 1;
    ((sum + den / 2) / den).min(100) as u8
}

fn blend_avg_u16(old: u16, v: u16, n: u32) -> u16 {
    if n == 0 {
        return v;
    }
    if n == u32::MAX {
        return old;
    }
    let sum = u64::from(old) * u64::from(n) + u64::from(v);
    let den = u64::from(n) + 1;
    ((sum + den / 2) / den).min(u16::MAX as u64) as u16
}

impl HistoryTable {
    /// 从 368 字节解码；任何魔数/版本/容量/保留位/长度/乱序非法都返回 `None`。
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < HISTORY_FILE_BYTES {
            return None;
        }
        if &bytes[0..4] != b"AHIS" || bytes[4] != 1 || bytes[5] != HISTORY_DAYS as u8 {
            return None;
        }
        if get_u16_le(bytes, 6) != 0 {
            return None;
        }
        let mut t = HISTORY_TABLE_EMPTY;
        let mut n = 0usize;
        let mut prev_day = 0u16;
        let mut i = 0usize;
        while i < HISTORY_DAYS {
            let off = HISTORY_HEADER_BYTES + i * HISTORY_RECORD_BYTES;
            let day = get_u16_le(bytes, off);
            let cpu = bytes[off + 2];
            let mem = bytes[off + 3];
            let disk = bytes[off + 4];
            let reserved = bytes[off + 5];
            let tasks = get_u16_le(bytes, off + 6);
            let samples = get_u32_le(bytes, off + 8);
            if reserved != 0 || cpu > 100 || mem > 100 || disk > 100 {
                return None;
            }
            if day == 0 {
                if samples != 0 || cpu != 0 || mem != 0 || disk != 0 || tasks != 0 {
                    return None;
                }
                // 空槽之后必须全为空槽。
                let mut j = i + 1;
                while j < HISTORY_DAYS {
                    let o2 = HISTORY_HEADER_BYTES + j * HISTORY_RECORD_BYTES;
                    let mut k = 0usize;
                    while k < HISTORY_RECORD_BYTES {
                        if bytes[o2 + k] != 0 {
                            return None;
                        }
                        k += 1;
                    }
                    j += 1;
                }
                break;
            }
            if samples == 0 || day <= prev_day {
                return None;
            }
            t.rows[n] = HistoryRow {
                day,
                cpu_pct: cpu,
                mem_pct: mem,
                disk_pct: disk,
                tasks,
                samples,
            };
            prev_day = day;
            n += 1;
            i += 1;
        }
        t.len = n as u8;
        Some(t)
    }

    /// 编码成固定 368 字节（空槽清零）。返回写入字节数（恒为 368）。
    pub fn encode(&self, out: &mut [u8; HISTORY_FILE_BYTES]) -> usize {
        out.fill(0);
        out[0..4].copy_from_slice(b"AHIS");
        out[4] = 1;
        out[5] = HISTORY_DAYS as u8;
        put_u16_le(out, 6, 0);
        let n = (self.len as usize).min(HISTORY_DAYS);
        let mut i = 0usize;
        while i < n {
            let r = self.rows[i];
            let off = HISTORY_HEADER_BYTES + i * HISTORY_RECORD_BYTES;
            put_u16_le(out, off, r.day);
            out[off + 2] = r.cpu_pct;
            out[off + 3] = r.mem_pct;
            out[off + 4] = r.disk_pct;
            out[off + 5] = 0;
            put_u16_le(out, off + 6, r.tasks);
            put_u32_le(out, off + 8, r.samples);
            i += 1;
        }
        HISTORY_FILE_BYTES
    }

    /// 开始一个新会话日：追加空记录；满 30 格时左移淘汰最旧。返回新 `day`。
    pub fn begin_session(&mut self) -> u16 {
        let n = (self.len as usize).min(HISTORY_DAYS);
        let mut max_day = 0u16;
        let mut i = 0usize;
        while i < n {
            if self.rows[i].day > max_day {
                max_day = self.rows[i].day;
            }
            i += 1;
        }
        let next = if max_day == u16::MAX { 1 } else { max_day + 1 };
        let row = HistoryRow {
            day: next,
            ..HISTORY_ROW_EMPTY
        };
        if n < HISTORY_DAYS {
            self.rows[n] = row;
            self.len = (n + 1) as u8;
        } else {
            let mut j = 0usize;
            while j + 1 < HISTORY_DAYS {
                self.rows[j] = self.rows[j + 1];
                j += 1;
            }
            self.rows[HISTORY_DAYS - 1] = row;
            self.len = HISTORY_DAYS as u8;
        }
        next
    }

    /// 把一帧采样并入最后一个会话日（加权平均）。空表时为空操作。
    pub fn record(&mut self, cpu_pct: u8, mem_pct: u8, disk_pct: u8, tasks: u16) {
        let n = (self.len as usize).min(HISTORY_DAYS);
        if n == 0 {
            return;
        }
        let r = &mut self.rows[n - 1];
        let old_n = r.samples;
        r.cpu_pct = blend_avg(r.cpu_pct, cpu_pct.min(100), old_n);
        r.mem_pct = blend_avg(r.mem_pct, mem_pct.min(100), old_n);
        r.disk_pct = blend_avg(r.disk_pct, disk_pct.min(100), old_n);
        r.tasks = blend_avg_u16(r.tasks, tasks, old_n);
        r.samples = old_n.saturating_add(1);
    }
}