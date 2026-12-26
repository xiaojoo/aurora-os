# ADR-829: 参考 Argus 重写任务监视器（内核 taskmon 接口 + AUI 三页监视器）

状态：已采纳（2026-12-24，ADR-828 之后）

关联：ADR-800（任务监视器初版：合成演示数据）、ADR-796（AUI 桌面事件循环）、
ADR-810/811（设置页接入真实内核数据、`SystemInfo`/`StorageInfo` 桥接范式）、
ADR-760（unsafe 收拢，本片不新增任何 unsafe）

参考：[`Ray-lea/Argus`](https://github.com/Ray-lea/Argus)（克隆基准 commit `0d4a6822fd9f`，
2026-12-24；一个 Rust 写的 Windows 任务管理器）。

## 背景

`crates/aui-desktop/src/apps/monitor.rs`（ADR-800）里的「任务监视器」是**合成演示数据**：
7 条写死的进程、`tick()` 用 LCG 随机游走生成 CPU/内存/磁盘/网络四条曲线，
`proc_len` 的「结束进程」只是把演示行从本地数组里删掉。它没有一条读数来自内核。

用户要求参考 Argus 重写任务监视器；Aurora 没有的接口要一并补上，先写文档、再写接口。

## 参考 Argus 的能力与 Aurora 对照

Argus 的九页（`crates/argus-view-logic/src/page.rs::Page::ALL`）：进程 / 性能 / 服务 / 启动 /
网络 / 历史 / 组件 / 设置 / 关于。逐项对照 Aurora 现有内核事实：

| Argus 能力 | Aurora 现状 | 本片结论 |
|---|---|---|
| 进程列表（名称/PID/CPU/内存/线程/状态、排序、选择、结束进程） | 只有任务槽（`Task`/`Proc`）事实，无统一查询接口 | **做成「进程」页（行=任务）**，新增内核 `taskmon` 接口 |
| 每进程 CPU 占用/CPU 时间 | 只有 `runs`（换入次数），无时间记账 | **新增 `sched` 换入/换出 TSC 记账**（纯记账，不改调度语义） |
| 每进程内存 | 用户任务：`mm::aspace_mapped_pages`；内核任务无堆账 | 用户任务显示 AS 映射页数；内核任务显示内核栈页数（如实标注） |
| 进程名 | 内核无进程名表（`ProcInfo` 只有 pid/gen/threads/job） | 由 `taskmon` 按规则合成（`boot`/`idle-N`/`kworker`/`kthread`/`proc-PID`），不冒充真实映像名 |
| 进程树/按应用分组/搜索/多选/批量结束 | 无父进程字段、无应用模型 | **不做**（见边界）；本片只做单行选择 + 排序 + 结束选中任务 |
| 优先级 / 效率模式 / CPU 亲和性 | 调度器是每 CPU 轮转（`pick_next`），无优先级/亲和性语义 | **不做**；改调度语义须另起 ADR（AGENTS 硬约束） |
| 进程检查（句柄/模块/线程） | 句柄表是全局表（ADR-179），无按进程查询接口 | **不做** |
| 性能页：CPU 每核心 + 历史 | 每 CPU 有 `ticks_of`、`state_of` 等只读快照；本片经任务周期记账差分得到每核占用 | **做成「性能」页**：CPU（每核条+历史）、内存、磁盘（复用 `StorageInfo`）、网络（显式「未接入」） |
| 性能页：频率/温度/功耗/GPU/SMART | 内核无这些传感器/接口 | **不做**，界面不伪造数字 |
| 历史页（30 天/每时刻最忙进程） | 无持久化采样 | **做成「历史」页**：AUI 内固定 40 拍环比采样（CPU/内存/磁盘/任务数），不落盘、不跨重启 |
| 服务 / 启动 / 连接 / 文件占用 / 规则 / 组件 | 无服务管理器、无启动项模型、无 socket 枚举接口 | **不做**（见边界） |

## 决策

### 1. 新增内核任务监视接口模块 `kernel/src/taskmon.rs`

单文件顶层模块，无条件编译（`main.rs` 里 `mod taskmon;`）。**零堆、零锁、零 unsafe、
不新增 syscall 号**：只读聚合 `sched` / `mm` / `time` / `arch::cpu` 的既有只读快照，
外加一个受保护动作（结束任务，走既有 `sched::terminate_task`）。

固定容量与状态码（`MAX_` 前缀留给容量基线表，这里沿用 `TASKMON_` 前缀，不是新容量承诺）：

```rust
pub const TASKMON_ROWS: usize = 64;   // 单次快照最多任务行
pub const TASKMON_NAME: usize = 20;   // 任务名最大字节数（UTF-8 截断在字符边界）

pub const TS_FREE: u8 = 0;            // 对应 sched::TaskState
pub const TS_RUNNABLE: u8 = 1;
pub const TS_RUNNING: u8 = 2;
pub const TS_BLOCKED: u8 = 3;
pub const TS_DONE: u8 = 4;

pub const TK_KERNEL: u8 = 0;          // 任务种类
pub const TK_USER: u8 = 1;

pub const TF_RESIDENT: u8 = 0x01;     // 常驻内核任务（idle/AP worker，不可结束）
pub const TF_PROTECTED: u8 = 0x02;    // 保护：boot 槽 0 / idle / resident
pub const TF_CURRENT: u8 = 0x04;      // 当前在某个 CPU 上运行
pub const TF_IDLE: u8 = 0x08;         // 该 CPU 的 idle 任务

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TaskRow {
    pub gidx: u16,          // 全局任务下标（MAX_TASKS_TOTAL = 2048）
    pub tid: u32,           // Task::id（槽位复用时判「同一住户」）
    pub pid: u16,           // 所属进程（内核任务 = proc::NO_PROC）
    pub cpu: u8,            // 所属 CPU
    pub state: u8,          // TS_*
    pub kind: u8,           // TK_*
    pub flags: u8,          // TF_* 位掩码
    pub name_len: u8,
    pub name: [u8; TASKMON_NAME],
    pub threads: u16,       // 同一 pid 的活任务数（内核任务 = 1）
    pub mem_pages: u32,     // 用户任务 = AS 映射页数；内核任务 = 内核栈页数
    pub cpu_cycles: u64,    // 累计在 CPU 上的 TSC 周期（见决策 2）
    pub runs: u64,          // 换入次数（sched::runs_of）
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SysSnapshot {
    pub tsc: u64,                  // 采样时刻 TSC（AUI 用它算环比分母）
    pub uptime_ms: u64,            // clock::uptime_micros()/1000；未标定 = 0
    pub cores: u8,                 // cpu::online_count()
    pub mem_total_pages: u64,      // mm::total_frames()
    pub mem_free_pages: u64,       // mm::free_frames()
    pub tasks_total: u16,          // state != Free 的任务数
    pub tasks_running: u16,        // state == Running
    pub tasks_runnable: u16,       // state == Runnable
    pub tasks_blocked: u16,        // state == Blocked(_)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskmonError { BadIndex, NotRunning, Protected, Busy }

/// 采一次样：按 gidx 升序把活任务填进 `out`，返回行数（≤ min(out.len(), TASKMON_ROWS)）；
/// 同时填 `sys`。行满即截断（`tasks_total` 仍是全量计数），调用方按 `tasks_total` 判截断。
pub fn snapshot(out: &mut [TaskRow], sys: &mut SysSnapshot) -> usize;

/// 结束一个任务。拒绝：越界（BadIndex）、Free（NotRunning）、boot/idle/resident（Protected）、
/// 任一 CPU 的当前任务（Busy）。成功走 `sched::terminate_task(gidx)`。
pub fn kill_task(gidx: u16) -> Result<(), TaskmonError>;
```

任务命名规则（确定性、不分配）：

1. 槽 0 → `boot`；
2. 该 CPU 的 idle 任务（`sched::idle_of(cpu)`）→ `idle-<cpu>`；
3. 用户任务（`sched::is_user`）→ `proc-<pid>`；
4. 其他常驻内核任务（`sched::is_resident`）→ `kworker-<cpu>`；
5. 其余内核任务 → `kthread-<cpu>`。

行字段来源全部是既有只读接口：`sched::{state_of,is_user,is_resident,proc_id_of,runs_of,
id_of,on_cpu_of,idle_of,stack_bounds,current_of,aspace_of}`、`mm::{aspace_mapped_pages,
total_frames,free_frames}`、`clock::uptime_micros`、`tsc::now`、`arch::x86_64::cpu::online_count`。

### 2. `sched` 新增 CPU 时间记账（纯记账，不改调度语义）

`Task` 增两个字段：

- `switch_tsc: u64`：换入时刻（`preempt_point` 换入分支 `runs += 1` 同处写入 `t0`）；
- `busy_tsc: u64`：已累计的在 CPU 周期数（换出分支在 `left_tsc = t0` 同处
  `if prev != 0 { busy_tsc += t0.saturating_sub(prev) }`）。

公开只读访问器：

```rust
/// 第 i 个任务累计占用 CPU 的 TSC 周期。当前正在运行的任务把「上次换入至今」也加上，
/// 其中 `now_tsc` 是这一拍的采样时刻（由调用方给出，本函数不引用 `time` 模块，
/// 避免在 ADR-044 的 `sched->time` 环内边上多出一个引用站点）。越界返回 0。
/// 只读快照（与 state_of 同形，不取 RUNQ）。
pub fn task_cpu_cycles(i: usize, now_tsc: u64) -> u64;
```

不改变 `pick_next`、`runs`、`left_tsc`、抢占点判据或任何中断/TLB 行为，只在换入/换出两次
已 `fetch/load` 的 `t0` 上做加减；开机第一段（boot 任务首次换入之前）不计入，如实记录为边界。
CPU 占比 `permille = Δcycles × 1000 / Δwall_cycles` 由 AUI 侧按环比计算（内核只给单调累计值，
易做宿主机单测）。

### 3. `aui-desktop` 数据契约（`apps/monitor.rs`）

```rust
pub const MON_TASKS: usize = 64;    // = TASKMON_ROWS
pub const MON_CORES: usize = 8;     // = arch MAX_CPUS
pub const MON_NAME_CAP: usize = 20; // = TASKMON_NAME
pub const MON_HIST: usize = 40;     // 性能/历史页采样点数

/// 一条任务行（显示用）。`cpu_permille` 是环比算出来的 0..=1000（1000 = 占满一个核）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MonTask {
    pub gidx: u16, pub tid: u32, pub pid: u16,
    pub cpu: u8, pub state: u8, pub kind: u8, pub flags: u8,
    pub name_len: u8, pub name: [u8; MON_NAME_CAP],
    pub threads: u16, pub mem_kb: u32, pub cpu_permille: u16,
    pub cycles: u64, pub runs: u64,
}

/// 内核一秒一拍回填的完整快照（零堆固定容量，Copy）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TaskSnapshot {
    pub tsc: u64, pub uptime_ms: u64, pub cores_online: u8,
    pub mem_total_pages: u64, pub mem_free_pages: u64,
    pub tasks_total: u16, pub tasks_running: u16, pub tasks_runnable: u16, pub tasks_blocked: u16,
    pub row_len: u8,
    pub rows: [MonTask; MON_TASKS],
}

/// 监视器向内核请求的动作（AUI→内核方向）。本片只有一个动作。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MonitorAction { KillTask { gidx: u16 } }
```

`MonitorState` 新接口（替代原 `proc_len: u8` / `Proc` / 假曲线）：

- `new()` / `design_default()`：宿主机演示数据（保留 7 条演示任务，仅供 host 测试与首帧占位；
  一旦 `apply_snapshot` 成功即为 live，不再随机游走）；
- `apply_snapshot(&mut self, snap: &TaskSnapshot) -> bool`：用 `(gidx, tid)` 匹配上一拍，
  按 `Δcycles / Δtsc` 计算每行 `cpu_permille`、每核占用、总 CPU% 并压入 `cpu_hist`；
  内存/磁盘占用压入 `mem_hist`/`disk_hist`；任务数压入 `tasks_hist`；返回是否有可见变化；
- `tick()`：演示模式继续随机游走；live 模式空转（真实数据只由 `apply_snapshot` 驱动）；
- `set_tab(0|1|2)`（进程 / 性能 / 历史）、`set_sort`、`click_row`、`scroll`；
- `row_count()` / `row_task(view_row)`（按排序键给出视图行）/ `selected_task()`；
- `request_end_selected() -> Option<MonitorAction>`：演示模式直接删本地行并写通知；
  live 模式返回 `KillTask` 并写「已请求结束 X」；受保护/未选中只写通知并返回 `None`；
- `note_kill_result(ok: bool)`：内核回执后写通知；
- `cpu_now() / mem_now() / disk_now() / mem_used_mib() / mem_total_mib() / cores() /
  core_count() / uptime_secs() / hist_*()` 等展示读取；
- `set_disk_used(permille: u8)`：由 `Desktop::apply_storage_info` 回填真实根卷已用比例。

`Desktop` 新桥接接口：

```rust
pub fn apply_task_snapshot(&mut self, snap: &TaskSnapshot) -> Update;
pub fn take_monitor_action(&mut self) -> Option<MonitorAction>;
pub fn note_monitor_kill(&mut self, ok: bool) -> Update;
```

### 4. AUI 三页界面（Argus 结构、Aurora 数据）

- 顶栏：分段控件 `进程 | 性能 | 历史`（`monitor_tabs_rect` 宽 198 = 3×66），右侧摘要
  `CPU xx% · 内存 xx% · 磁盘 xx% · 任务 N`。
- **进程页**：表头 6 列——`名称 | CPU | 内存 | 线程 | 状态 | PID`（名称/CPU/内存/PID 可点排序）；
  行内状态圆点（运行=绿 / 就绪=强调色 / 阻塞=警告色 / 其余=灰）、受保护盾牌、
  `idle` 任务状态显示「空闲」；底栏摘要 `共 N 个任务 · 运行 R · 内核 K / 用户 U`，
  通知文本与右键「结束任务」按钮（原「结束进程」）。列表滚动复用 `scroll`。
- **性能页**：2×2 卡片——CPU（每核占用条 + 40 拍历史）、内存（已用/总量 + 历史）、
  磁盘（真实 `StorageInfo` 已用比例 + 历史）、网络（数值 `—`，副标题 `未接入（内核无字节计数接口）`，
  不画假曲线）。没有数据时（内核未回填）卡片显示 `—` 而不是编数字。
- **历史页**：最近 `MON_HIST` 拍采样（新→旧，列表可滚），列 `时间 | CPU | 内存 | 磁盘 | 任务`，
  时间取 `uptime_secs` 的 `mm:ss`；只存在 AUI 状态里，不落盘、不跨重启。

### 5. 内核桥接（`kernel/src/main.rs::desktop_ui_loop`）

- 启动首帧前调用一次 `kernel_task_snapshot()` 回填（与 `kernel_system_info` 同形）；
- 每秒（`uptime_micros / 1_000_000` 变化）采样一次并 `desktop.apply_task_snapshot(&snap)`；
- 每拍事件处理后消费 `desktop.take_monitor_action()`：`KillTask { gidx }` 调
  `crate::taskmon::kill_task(gidx)`，成功/失败分别 `desktop.note_monitor_kill(ok)` 并打日志
  `desktop-ui: 任务监视 kill gidx=<n> result=ok|err(<e>)`；
- 启动时打一行读数：`desktop-ui: 任务监视 首拍 tasks=<n> running=<r> cores=<c>`
  （行数、截断与否按 `tasks_total` 如实写，不把 64 行上限冒充全量）。

`kernel_task_snapshot()` 把 `TaskRow.cpu_cycles` 换算成 `MonTask.cycles`、`mem_pages` 换算成
`mem_kb`（×4），并在 AUI 侧用 `(gidx, tid)` 环比算 `cpu_permille`——内核不保存跨拍状态。

## 验证

- 内核 ktest `t_taskmon_interface`（`kernel/src/ktests/diag/taskmon.rs`）：
  - S1 快照含当前 CPU 的当前任务（`TF_CURRENT`）、`tasks_running ≥ 1`、行内 `gidx` 升序、
    名称规则成立（boot / idle-<cpu> / kworker）；
  - S2 保护负样本：`kill_task(0)`、`kill_task(idle_of(cpu))`、`kill_task(当前任务 gidx)`、
    `kill_task(越界)` 分别返回 `Protected`/`Protected`/`Protected` 或 `Busy`/`BadIndex`，且任务数不变
    （ktests 跑在 boot 任务上下文，当前任务即槽 0，保护优先于 Busy；非受保护当前任务才返回 `Busy`）；
  - S3 周期记账单调：同一任务两次采样 `task_cpu_cycles(i, now)` 不下降；
  - 负样本：把 `TF_PROTECTED` 判据去掉，S2 的 boot/idle 两格必须红（保护判据是 S2 的主负样本；
    ktests 上下文里当前任务就是受保护的 boot，`Busy` 分支只在非受保护当前任务上可达）。
  - 实测（`run-275407`，默认档 QEMU）：`ktests: total=113 passed=113 failed=0`、`verdict: PASS`，
    `t_taskmon_interface -> ok`，判据行
    `taskmon: rows=8 total=8 running=4 cores=4 c0=198370204 c1=203196415 me_protected=true
    boot=Err(Protected) idle=Err(Protected) cur=Err(Protected) bad=Err(BadIndex)`。
- 宿主机 `cargo test -p aui-desktop monitor`：**5 passed / 0 failed**。保留并重写
  `monitor_tabs_sorting_and_end_process`，新增 `monitor_snapshot_computes_cpu_permille_and_history`、
  `monitor_live_kill_emits_action`、`monitor_three_tabs_render_and_dirty_match_full`。
  全量 `aui-desktop` 为 132 passed / 1 failed，失败项
  `editor_titlebar_controls_share_caption_row_and_dark_chrome`（12 vs 15）属并行会话的编辑器标题栏改动，
  与本片无关。宿主读数见 `docs/BASELINE.md`（host_tests=1458）。
- 静态门禁：`python tools/aurora.py check` **56/56 ok**（含 `module-interfaces` 的 taskmon 双向对账）。
  收尾时修正了两处门禁红：① `taskmon` 不引用 `sched` 的 `pub const fn`（`cpu_of`/`slot_of`/`gidx`
  不在 `check-module-interfaces` 的 `pub fn` 口径内），改按 `sched::MAX_TASKS` 自行拆下标；
  ② `task_cpu_cycles(i, now_tsc)` 的 `now_tsc` 由调用方给出（`taskmon::snapshot` 用同一拍的
  `tsc::now()`），不在 `sched` 内多出一条 `time` 引用，避免 ADR-044 的 `sched->time` 环内边
  站点数 29→30。
- 内核构建：`--features live-iso,desktop-ui` 与默认档 `cargo check --target x86_64-unknown-none` 均通过。
- 未验证（如实写）：QEMU/OVMF/KVM 实拍画面与 `desktop-ui: 任务监视 ...` 串口行、真机、
  CPU 占比在真实多核负载下的准确度。

## 边界

- **不新增 syscall 号**：`taskmon` 只给内核内消费者（`desktop-ui` 桥接与 ktest）使用；
  ring3 若要读任务快照（例如用户态 `top`），需要另立 ADR 定义号段与 capability 校验。
- 进程名是规则合成的，不是可执行映像名；内核没有进程名表。
- 优先级、CPU 亲和性、挂起、进程树、按应用分组、服务/启动/连接/文件占用/规则均**未实现**，
  界面不画入口也不伪造数据。
- 网络吞吐没有内核字节计数接口，性能页显式显示「未接入」；磁盘只有静态用量，没有活动速率；
  CPU 频率/温度/功耗/GPU/SMART 均无接口。
- 历史只保留内存里的 40 拍（约 40 秒），不是 Argus 的 30 天持久历史。
- 任务行上限 64：活跃任务超过 64 时只显示前 64 行（`tasks_total` 仍是全量计数，界面标 `N+`）。