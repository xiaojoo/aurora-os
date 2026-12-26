# ADR-873：阶段 C 第四片——SIGCHLD 子进程收工通知

状态：提议（草案，2026-12-27；阶段 C 第四片 C4 已实施并实测，阶段 C 余项未做）

关联：ADR-858（阶段 C 路线：信号屏蔽、kill 走信号、`EINTR`、`SIGCHLD`/wait）、ADR-869（C1：默认动作表、不可捕获语义、槽状态清理）、ADR-870（C2：18/29 kill 走 SIGKILL 与阻塞唤醒）、ADR-872（C3：`EINTR` 与普通信号唤醒阻塞）、ADR-177（信号族 67/68/69）、ADR-044（模块接口站点棘轮）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/design/user-abi-capability.md`、`docs/Aurora OS 开发手册（企业级）V1.2.md`、`docs/architecture/module-interfaces.toml`、`BACKLOG.md`

---

## 背景

C1–C3 已把信号默认动作、18/29 `kill` 走 `SIGKILL`、以及普通信号唤醒阻塞与 `EINTR` 接通后，阶段 C 仍缺「子进程收工时父进程能收到 `SIGCHLD`」这一条：

1. `proc::proc_thread_exited` 只在最后一条线程退出时把进程 `signal` 置成 `SIG_TERMINATED | exit_code` 并从 `threads` 减一，但减完就结束，没有任何父侧通知；父进程若没有预先持着子进程的 Proc 句柄去走 17/19 等待，就收不到子进程结束事件。
2. 空进程（只有 Proc/AS、一条线程都没建起来就被 18 号终止）走 `proc_terminate_empty` 的独立分支，同样不会通知父进程，父侧 `proc_reap` 也容易被误判为没收工。
3. 父进程槽号会被复用。如果子进程只记一个 `parent_pid`，父进程槽销毁后再被新进程占用时，旧子进程迟到的收工通知可能把 `SIGCHLD` 错投给新住户（ABA）。
4. 子进程收工出口可能位于持 `RUNQ` 临界区或 `st_atomic()` 锁外原子写路径中；若在锁内直接去取 VMM/调度锁投递信号，会破坏既有锁序与等待队列契约。

本片只做「子进程最后一条线程退出（以及空进程经 18 号终止）时，按父进程创建时记录的世代校验后，给父进程投递 `SIGCHLD`(17)」；已有 17/19 进程等待（`SYS_OBJECT_WAIT` / `WAIT_TERMINATED`）的行为保持不变；真实作业控制、信号嵌套/`sigaltstack`、Core 文件、handler-active 时 `SIGKILL` 的边界仍不在本片。

## 决策

### 1. `SIGCHLD` 常量与模块接口

- `kernel/src/sched/signal.rs` 新增 `pub const SIGCHLD: u32 = 17`（Linux x86-64 信号号，默认动作 Ignore；在 C1 的 `sigdefault.rs` 表里 17 已属于 Ignore 类）。
- `docs/architecture/module-interfaces.toml` 的 `sched` 模块 `public_api` 增加 `"signal::SIGCHLD"`。
- 不新增 syscall 号、错误码、锁或 rank；`sched->memory` 棘轮保持 265（`proc_finish_empty` 复用既有 `mm::with_vmm_lock` 站点，没有新增 `with_vmm_lock` 调用）。

### 2. 父身份原子化与父世代校验

- `kernel/src/sched/proc.rs`：
  - `ProcEntry.parent_pid` 由 `u16` 改为 `AtomicU16`，新增 `parent_gen: AtomicU32`；`PROC_EMPTY` 同步初始化为 `NO_PROC` / `0`。
  - `proc_create_with_parent(job, parent_pid)` 在 VMM 临界区内创建子槽时，读取父槽当前 `gen` 写入 `parent_gen`（父不存在或 `NO_PROC` 时为 0），写入 `parent_pid` 与 `parent_gen` 再发布 `used`。
  - `proc_info` 改原子 `load`；`st_atomic()` 的锁外只碰原子字段注释扩展到 `parent_pid`/`parent_gen`。
  - `proc_thread_exited(proc_id, exit_code)` 返回类型改为 `Option<(u16, u32)>`：只有 `threads.fetch_sub(1)` 返回 `prev == 1`（最后一条线程）且父身份有效（`ppid != NO_PROC && pgen != 0`）时返回 `Some((parent_pid, parent_gen))`；读取父身份在发布 `SIG_TERMINATED` 之前完成，避免与紧随其后的 `proc_reap` 复位槽位竞争；每条线程仍照常减计数、`prev <= 1` 仍写终止态。
  - `proc_finish_empty` 返回类型改为 `Result<(Option<(u16, u64, usize)>, Option<(u16, u32)>), ProcError>`：原有清理三元组保留在第一项，空进程终止分支在置终止态时读取父身份并作为第二项返回；`proc_discard` 解构后保持原清理逻辑；`proc_terminate_empty` 返回 `Result<Option<(u16, u32)>, ProcError>` 把父身份交给 18 号路径。
  - 仅最后一条线程退出时通知，避免多线程子进程每条线程退出都向父进程重复发 `SIGCHLD`（Linux 只在进程级状态变化时通知）；`proc_discard` 是显式销毁半成品，不算正常收工通知。

### 3. 调度层在锁外投递：`notify_child_exit`

- `kernel/src/sched/mod.rs` 新增私有 `fn notify_child_exit(parent: Option<(u16, u32)>)`：
  - `None`、`pid == NO_PROC`、`pgen == 0` 或 `!proc::proc_live(pid, pgen)` 直接返回（父槽已销毁或被复用 ⇒ 拒绝旧世代通知，防 ABA）。
  - 扫描 `0..MAX_TASKS_TOTAL` 中 `proc_id_of(gi) == pid` 且状态为 `Running | Runnable | Blocked(_)` 的线程：优先选 `signal::handler_of(gi, SIGCHLD) != 0` 的线程并 `signal::raise(gi, SIGCHLD)` 后返回；否则记录第一个候选作为 fallback，扫描结束后对 fallback 调 `signal::raise`。
  - 前提写明：**调用方不得持有 RUNQ/VMM/等待队列锁**。`proc_thread_exited` 自身仍只是锁外原子写；调度层在放掉 RUNQ 临界区之后才调用 `notify_child_exit`，信号 raise 由 C3 的 `interrupt_pending` 机制唤醒阻塞父线程。
- 四个线程收工出口改为先收集 `child_parent`，放锁后通知：
  - `terminate_task_checked`（18/29 及内部终止路径）：在释放 RUNQ、处理 `release_owned_checked` 之后调用 `notify_child_exit(child_parent)`；
  - `trampoline`（用户任务返回/退出蹦床）：置 `TaskState::Done` 后调用；
  - `finish_current`（正常收工）：`RUNQ` 临界区返回 `child_parent` 后在锁外调用；
  - `kill_current_code`（被杀收工）：同 `finish_current`，在锁外调用。

### 4. 18 号空进程分支通知

- `kernel/src/sched/user.rs::sys_process_kill_core` 在 `killed == 0` 的空进程分支把原来的 `let _ = proc_terminate_empty(pid, pgen, 1);` 改为：成功返回 `Ok(parent)` 时调用 `crate::sched::notify_child_exit(parent)`，使完全没有线程的半成品被 18 号终止时父进程同样收到一次 `SIGCHLD`。

### 5. 既有等待语义保持不变

- 17/19 号 `SYS_OBJECT_WAIT` 仍按父进程持有的 Proc 句柄和 `task_wait_signal(TW_PROC)` / `proc_signal` 等既有路径工作；C4 只增加收工通知，不改这些等待的返回值、超时或 `EINTR` 行为。
- `SIGCHLD` 无 handler 时按 C1 默认动作表 Ignore：`raise` 直接消费并计 `IGNORED`（`default_ignored()` +1），不会留在 pending；父进程注册了 handler 时进入 pending 并由现有投递路径在返回 ring3 时跳转 handler。

### 6. 测试扩展与日志契约

- `kernel/src/ktests/syscall/user.rs` 的 `t_signal_roundtrip` 新增 L 段（不新增 ktest 行，handles/pipe 总行数保持 173/177），新增 `sigchld_worker`（阻塞在空闲 qid=14 的 `wait_while_until`，200 tick 兜底）：
  - L1 单线程子进程收工：在 Job 内建父 P 与子 C1（`proc_create_with_parent` + `proc_attach_thread` + worker 绑定 C1），当前测试任务临时挂到 P 当父线程并注册 17 handler；通过授予的 Proc 句柄走 18 号杀 C1（期望返回 1），断言 `interrupt_pending`、投递跳转 handler（`rip==handler`、`rsp<lrsp`、`rdi==17`、`delivered+1`、`active_of==17`），`SIGRETURN` 后 `rip/rsp` 恢复且 active 清 0，默认忽略计数不增，C1 已终止、可 `proc_reap`、句柄可关、worker 不再活跃。
  - L2 两线程子进程只通知一次：注销 handler，建 C2 挂两条 `sigchld_worker` 线程；18 号杀 C2 期望返回 2，`default_ignored` 只 +1（每条线程都通知会 +2），pending 为 0 且 C2 已终止、可 reap。
  - L3 空进程路径：建无线程子进程 C3，18 号杀（期望返回 0），`proc_is_terminated`、`default_ignored` +1、`proc_reap` 成功。
  - L4 父世代负样本：在 P 仍存活时建子进程 C4（挂一条 worker），把测试任务临时切回原 proc_id 后 `proc_discard(P)`；`proc_create` 复用同一 pid（P2==P）但 gen 更大，测试任务重新挂到 P2 并注册 17 handler；18 号杀 C4 时期望 `parent_gen` 校验失败：不产生 pending 17、`default_ignored` 不增，C4 仍正常终止并可 reap。
- 日志在 `signal:` 行新增 `L(handler投递=... 多线程一次=... 空进程=... 世代拒=...)` 四格并纳入 `ok`。
- `tools/syzkaller/aurora_numbers.txt` 由 `tools/gen_syzkaller_numbers.py` 重生成：仅更新 `kernel/src/sched/user.rs` 的 sha256 头，条目仍 96 条（未新增 syscall 号）。

## 备选方案

1. **把 `parent_gen` 也放进 `ProcEntry` 的一个原子 u64 打包**：不选。`AtomicU16` 与 `AtomicU32` 两个字段在现架构下最直观，且读取点只需要在 `prev == 1` 时各 load 一次；合成打包会把 `parent_pid`/`parent_gen` 的更新和读取变成位运算，增加复杂度而无收益。
2. **在 `proc_thread_exited` 里直接调用 `signal::raise` 通知父进程**：不选。`proc_thread_exited` 在 `st_atomic()` 锁外原子上下文、部分调用方在 RUNQ 临界区内；直接 raise 可能取 VMM（`proc_live`）或等待队列锁，破坏锁序并留下死锁窗口。改为返回父身份，由调度层在放锁后通知。
3. **只记 `parent_pid` 不做世代校验**：不选。父槽号会被复用，旧子进程收工将把 `SIGCHLD` 投给新住户；ADR-873 的 L4 负样本专门抓该变异（M2）。
4. **每条线程退出都通知父进程**：不选。Linux 的 `SIGCHLD` 是进程级通知，多线程子进程每条线程退出都 raise 会让父进程的默认忽略计数/信号次数翻倍；`prev == 1` 才返回父身份，L2 用 `default_ignored == +1` 作证（M3）。
5. **给父进程单独建一个内核等待队列/邮箱**：不选。现有 `signal::raise` + `interrupt_pending` 已能把通知送进父进程 pending 并唤醒阻塞等待；新增全局队列会引入新锁/rank 与生命周期问题，超出本片所需。
6. **空进程终止也走 `terminate_task_checked` 统一路径**：不选。空进程没有 Task，18 号分支已有 `proc_terminate_empty` 专用路径；本片只在该路径补通知，不重构空进程清理。

## 影响

- **代码**：修改 `kernel/src/sched/proc.rs`（父身份原子量、`proc_thread_exited`/`proc_finish_empty`/`proc_terminate_empty`/`proc_discard`/`proc_info` 适配）、`kernel/src/sched/signal.rs`（`SIGCHLD`）、`kernel/src/sched/mod.rs`（`notify_child_exit` 与四个收工出口锁外通知）、`kernel/src/sched/user.rs`（18 号空进程分支通知）、`kernel/src/ktests/syscall/user.rs`（L 段与 `sigchld_worker`）、`docs/architecture/module-interfaces.toml`（`signal::SIGCHLD`）、`tools/syzkaller/aurora_numbers.txt`（号表哈希刷新）。
- **行为**：
  - 子进程最后一条线程退出（包括经 18 号被 `SIGKILL` 收掉、正常 `finish_current`、用户任务返回/`kill_current_code`）时，父进程（若槽世代仍匹配且仍活跃）收到 `SIGCHLD=17`；
  - 父进程注册了 17 handler 时，`SIGCHLD` 进入 pending 并可按既有信号投递路径跳转 handler（阻塞父线程会被 C3 的 `interrupt_pending` 唤醒）；无 handler 时按 C1 默认 Ignore 立即消费并计 `IGNORED`；
  - 多线程子进程只在最后一条线程退出时通知一次；父槽被销毁并复用后，旧子进程的收工通知因 `proc_live(pid, old_gen)` 失败被丢弃，不再错投新住户；
  - 空进程经 18 号终止时父进程也收到一次 `SIGCHLD`；
  - 17/19 进程等待的既有 ABI 与返回语义不变；不新增 syscall/错误码/锁/rank/unsafe。
- **ABI/日志契约**：无新 syscall 号与错误码；`t_signal_roundtrip` 日志新增 L 段四格；ktests 总数保持 handles 173、pipe 177；`signal::SIGCHLD` 新增 public_api。
- **基线/清单**：`sched->memory` 保持 265；`sched->arch`/`sched->sync`/`sched->time` 不变；零新锁/rank/unsafe（unsafe 总数保持 684）；不改 Cargo workspace/宿主测试/SBOM/包数；ADR 索引 +1。
- **文档**：新增 ADR-873；ADR-858/869/870/872/177 加 C4 补记；GAP 分析、ABI 文档、开发手册、BACKLOG、INDEX 同步。

## 验收与证据（2026-12-27 实测）

- **最终源码**：`kernel/src/sched/mod.rs` sha256 `85ab45a6b089d3714a422ea85e8860ebdcf51a869e8612c20fbe596c6c4cc23c`；`kernel/src/sched/proc.rs` `f46c5205e6aa88f4009ee3ce9f45a21525e8fc6d7b416a8a2898a2a852f5e895`；`kernel/src/sched/user.rs` `440724640a9bc16cc7473963242449190bb1596a8801d8cf19be306541e73190`；`kernel/src/sched/signal.rs` `71085b65eecea3b11a61df761dec3e137f7eb4d6cf52d5c9723ba080dba948e4`；`kernel/src/ktests/syscall/user.rs` `737fee4865a2781719b92e31be02c782593171c4ab24a1496cc716276dc25f1b`。
- **默认档构建**：`python tools/aurora.py build` rc=0、零警告，内核 **26,009,208 字节**（`build/build-873-default-final.log`）。
- **handles 档最终正样本**：`python tools/aurora.py run --features handles --timeout 480` → **PASS(33)**，ELF sha256 `f8b82b3c424b8ad9fd10b0885bf306cfdd161757cf1dce262533d32d6d23fd72`、**33,179,072 字节**，耗时 21.8s，`ktests: total=173 passed=173 failed=0 table_invalid=false`（`build/run-873-handles-final.log`，串口 `build/run-045.log`）：
  - `signal: ... K(屏蔽遮挡=true event中断=true 码-19=true wait中断=true) L(handler投递=true 多线程一次=true 空进程=true 世代拒=true) J(槽清=true 回收清=true 默认终止=true) ⇒ true`。
- **pipe 档最终正样本**：`python tools/aurora.py run --features pipe --timeout 480` → **PASS(33)**，ELF sha256 `4447bcd2fdac6a4a6d2f41cb2ec4719172e118542336a3ba15d3b4f9e78c0e29`、**33,513,848 字节**，耗时 22.9s，`ktests: total=177 passed=177 failed=0 table_invalid=false`，`signal:` 行 L 四格全 true（`build/run-873-pipe.log`，串口 `build/run-046.log`）。
- **最终源码变异 M1（`kernel/src/sched/mod.rs` 去掉 `terminate_task_checked` 末尾 `notify_child_exit(child_parent)`；ELF `ee49ca643f3d3f7d203b5f427c27edfd45b80400d93fea24535fd099e85512bd`、33,178,872 字节）**：QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，L 段 `handler投递=false 多线程一次=false 空进程=true 世代拒=true`（`build/run-873-m1.log` / 串口 `build/run-040.log`）。
- **最终源码变异 M2（`kernel/src/sched/mod.rs::notify_child_exit` 去掉 `!proc::proc_live(pid, pgen)` 世代校验；ELF `a1d852e6ea93d7bf97f10b466772982194efa0c777d67867c21081dea5a1c14f`、33,177,376 字节）**：QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，L 段 `handler投递=true 多线程一次=true 空进程=true 世代拒=false`（`build/run-873-m2.log` / 串口 `build/run-041.log`）。
- **最终源码变异 M3（`kernel/src/sched/proc.rs::proc_thread_exited` 改成每条线程退出都返回父身份；ELF `f9316f387914e7faeb9af900c3a58df18eff0ed2301e1853a21f8fba8b1d0291`、33,179,912 字节）**：QEMU **FAIL(35)**，`ktests: total=173 passed=171 failed=2`，L 段 `handler投递=true 多线程一次=false 空进程=true 世代拒=true`（`build/run-873-m3.log` / 串口 `build/run-043.log`）。注：首次只改 `prev == 1` 内层条件因外层 `if prev <= 1` 等价而无行为变化（PASS），改为外层 `prev >= 1` + 内层放行后才是有效变异并证红。
- **最终源码变异 M4（`kernel/src/sched/user.rs::sys_process_kill_core` 空进程分支去掉 `notify_child_exit(parent)`；ELF `5a7a300090612f504194a96888cfe709ccb379ddf931f00c0ba4b0ea89828828`、33,177,880 字节）**：QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，L 段 `handler投递=true 多线程一次=true 空进程=false 世代拒=true`（`build/run-873-m4.log` / 串口 `build/run-044.log`）。
- **还原复绿**：三个被变异文件从备份逐字节还原并核对 sha256 与最终源码一致、刷新 mtime 后重跑 handles/pipe 均 PASS(33)，handles 最终 ELF 为 `f8b82b3c424b…`（`build/run-873-handles-final.log` / 串口 `build/run-045.log`）。
- **静态门禁**：`python tools/aurora.py check` → **56/56、退出 0**（`build/check-873-final.log`；`check-module-interfaces`、`check-syzkaller-desc`、`check-interface-change`、`check-assembly-fresh` 均绿）。

## 迁移与回滚

- 迁移：父进程若已注册 `SIGCHLD` handler，子进程收工（含 18 号杀子进程、用户任务退出、空进程终止）现在会收到 17 并可能在返回 ring3 时跳转 handler；无 handler 时默认 Ignore 并计 `IGNORED`，不改变阻塞等待结果。依赖「父进程永远收不到子进程结束信号」或假设每条线程退出都会通知的代码需调整。
- 回滚：把 `kernel/src/sched/{mod.rs,proc.rs,signal.rs,user.rs}`、`kernel/src/ktests/syscall/user.rs`、`docs/architecture/module-interfaces.toml`、`tools/syzkaller/aurora_numbers.txt` 还原到 C3 提交 `3859617e`；撤销 ADR-873 及 ADR-858/869/870/872/177/GAP/ABI/手册/BACKLOG/INDEX 的本轮改动。

## 未决与未验证

1. **`SIGCHLD` 仅进程级收工通知，不携带子进程身份/退出状态**：当前 `signal::raise(gi, SIGCHLD)` 只置 pending 位，不提供 `siginfo`/子 pid/退出码；父进程若需要知道是哪个子进程结束，仍需通过既有 17/19 等待或其它查询接口。`SIGCHLD` 在 pending 位上的自然合并未做 Linux 级 `siginfo` 队列。
2. **多线程父进程的目标线程选择是近似实现**：`notify_child_exit` 优先选注册了 `SIGCHLD` handler 的线程，否则回退第一个活跃线程；尚未实现 Linux 级按线程组共享 pending/屏蔽字与 `SIGCHLD` 目标选择，也未处理父进程全部线程都屏蔽 17 时的专门语义。
3. **阶段 C 余项（未做）**：真实作业控制（Stop/Continue 仍按 `DROPPED` 丢弃）、信号嵌套/`sigaltstack`、Core 文件、handler-active 时 `SIGKILL`（仍按 ADR-870 的 3 秒兜底、退出码可能为 1）；`sys_event_wait` 有限超时用微秒 deadline 而 timer wheel 按 TSC cycles 比较的既有缺陷未修（见 ADR-872 未决）。
4. **未验证**：整链 `test` 126 行矩阵、其它特性档、Miri/fuzz、多核并发信号/收工通知压力、真机 M7；`SIGCHLD` 在真实用户态程序中的 handler 投递只由内核 ktest L1 合成帧验证，未跑用户态 ELF 冒烟。
5. **工程状态**：本片在隔离 worktree `H:\aurora-os-c1` 完成（基线 C3 提交 `3859617e`），主工作树 `H:\aurora-os` 的并行未提交改动未带入；AOCI MCP 在本会话不可用，仓库认知索引未更新。

## 补记（2026-12-27，ADR-874——阶段 C 第五片 C5）

本 ADR 未决第 3 条中的「handler-active 时 `SIGKILL` 仍按 ADR-870 的 3 秒兜底」已由 ADR-874 解决：`signal::take_kill_pending` 原子消费 9 号 pending 位，`user::deliver` 在 `active_of` 早退与普通 `take_pending` 之前先处理它，命中即 `park_fields(137)` 立即终止并计 `default_terminated`；普通信号不嵌套、`SIGCHLD` 收工通知与 17/19 既有等待语义均不变。判据与变异详见 ADR-874。

## 补记（2026-12-27，ADR-875——阶段 C 第六片 C6）

本 ADR 未决第 3 条中的「`sys_event_wait` 有限超时用微秒 deadline 而 timer wheel 按 TSC cycles 比较」已由 ADR-875 修复：私有 `event_wait_deadline(timeout_ms)` 复用既有 `wait_cycles`（标定 `clock::hz()` 唯一站点）向上取整换算成 TSC cycles 绝对截止点；未标定仍立即返回 `0`，极大超时溢出按 `u64::MAX` 保持无限等待；`t_signal_roundtrip` K 段新增 K3 有限超时回归并证红旧微秒口径。`SIGCHLD` 收工通知、siginfo/子 pid/退出码缺失、多线程父进程目标线程近似选择、真实作业控制、信号嵌套/`sigaltstack`、Core 文件与 18/29 超时兜底仍按本 ADR/ADR-874 未决。详见 ADR-875。
## 补记（2026-12-27，ADR-876——阶段 C 第七片 C7）

本 ADR 未决第 3 条中的真实作业控制已由 ADR-876 落地最小信号层状态机：默认 Stop 停进 `Blocked(STOP_TOKEN)`、SIGCONT 清 Stop 位并唤醒停止态目标，停止态只被默认致命动作/SIGCONT 唤醒；`SIGCHLD` 收工通知、siginfo/子 pid/退出码缺失与多线程父进程目标线程近似选择均保持本 ADR 口径不变；信号嵌套/`sigaltstack`、Core 文件、18/29 超时兜底仍未做。详见 ADR-876。

## 补记（2026-12-27，ADR-877——阶段 C 第八片 C8）

本 ADR 未决中的「信号嵌套/`sigaltstack`」已由 ADR-877 落地：新增 `SYS_SIGALTSTACK=100` 与 `SA_ONSTACK`/`SA_NODEFER`、224 B v2 信号帧、`deliver` 允许嵌套并自动屏蔽当前信号、`sigreturn` 恢复 saved active/mask；`SIGCHLD` 通知仍只在无 handler 默认 Ignore 或 pending 路径挂 17 号位，不携带 `siginfo_t`/子 pid/退出码，多线程父进程目标线程仍为近似选择，这些未做项与 18/29 超时兜底不变；详见 ADR-877。
## 补记（2026-12-27，ADR-878 C9）

- 本 ADR 的 `notify_child_exit(Option<(parent_pid,parent_gen)>)` 已由 **ADR-878 C9** 升级：`proc_thread_exited`/`proc_terminate_empty`/`proc_finish_empty` 返回 `ChildExit{parent_pid,parent_gen,child_pid,exit_code}`；通知前先写入每任务 56 bit 打包 `siginfo`（`CLD_EXITED`/`CLD_KILLED`、子 pid、退出码/状态）；父线程不再「第一条有 handler 即投」，改按五档评分（有 handler+未屏蔽+阻塞等待最优，排除 `Blocked(STOP_TOKEN)`，同分最小 gi）选择。标准信号合并语义下只保留最近一次子进程退出记录；128 B `siginfo` 尚未写用户栈（C11）。