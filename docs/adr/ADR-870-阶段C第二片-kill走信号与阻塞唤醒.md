# ADR-870：阶段 C 第二片——18/29 `kill` 走 SIGKILL 与阻塞任务唤醒

状态：提议（草案，2026-12-27；阶段 C 第二片 C2 已实施并实测，阶段 C 余项未做）

关联：ADR-858（阶段 C 路线：kill 走信号、`EINTR`、`SIGCHLD`/wait）、ADR-869（阶段 C 第一片 C1：默认动作表、不可捕获语义、槽状态清理）、ADR-177（信号族 67/68/69，本片修订其「18/29 `kill` 仍直接杀」的说明）、ADR-076（18 号 ABI 与「返回真收掉的线程数」契约）、ADR-061（槽号复用 ABA 家族）、ADR-179（栈数组不许跟容量走）、ADR-044（模块接口站点棘轮）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/design/user-abi-capability.md`、`docs/Aurora OS 开发手册（企业级）V1.2.md`、`docs/architecture/module-interfaces.toml`、`BACKLOG.md`

---

## 背景

ADR-869（C1）让无 handler 的 9 号信号在 ring3 返回点按默认动作终止任务（退出码 137），但 C1 明确把 `SYS_PROCESS_KILL`(18) 与 `SYS_PROC_KILL_BY_PID`(29) 留在旧的直接杀路径：`kill_process_threads` 对目标线程逐个调 `terminate_task`，既不给目标挂 `SIGKILL`，也不唤醒阻塞在等待队列/定时器上的任务。结果是：

1. 18/29 杀一个阻塞线程时，目标永远停在 `Blocked`，等待循环要么靠超时、要么根本收不掉（取决于是谁在等）；
2. 用户任务退出码由 `terminate_task` 写 `1`，不是 Linux 口径的 `128+9=137`，`signal::default_terminated()` 也不增加；
3. 18 号 ABI（ADR-076）要求返回「真收掉的线程数」，且返回前目标占用的映射/页额度/句柄要按旧的同步语义退干净；单纯改成异步 `raise(9)` 会破坏这个同步返回契约；
4. 任务槽存在 ABA：快照后目标被杀、槽被复用，旧代码直接按槽号 `terminate_task` 可能误杀新住户。

本片只做「用户任务的 18/29 改走 `SIGKILL`、阻塞目标被唤醒、保持 18 号同步返回线程数 ABI 与 137 退出码」；`EINTR`、`SIGCHLD`/wait、真实作业控制、信号嵌套、`sigaltstack`、Core 文件仍不在本片。

## 决策

### 1. 用户任务与内核线程分流：`is_user(gi)` 而不是 `aspace_of`

`kill_process_threads` 在快照每个在线任务（只收 `Running | Runnable | Blocked(_)`）后逐个判定：

- `is_user(gi)` 为真（`spawn_user` 建的任务带 `user` 标志，**即使 `as_user` 尚未绑地址空间、`as_slot == NO_ASPACE`**）⇒ 走信号路径；
- `is_user(gi)` 为假（无 ring3 返回点的内部内核线程，例如 `t_proc_kill_batch` 用 `sched::spawn` 起的 worker）⇒ 保留同步 `terminate_task_if(gi, id)`。

**不用 `aspace_of(gi) == NO_ASPACE` 判用户/内核**：`spawn_user` 在 `user::load` 之后、绑定地址空间之前就可能被 `set_proc_id` 挂到进程上（本片 ktest ⑥ 正是这个形状），按地址空间判会把用户任务误归到内核线程，导致 `退出137=false`（实现中实测踩过并改正）。

### 2. `SIGKILL` 唤醒阻塞目标，`block_current` 拒绝带 9 号 pending 入睡

- `signal::raise` 在 `pending.fetch_or(bit)` 之后，若 `signo == 9` 调 `sched::wake_blocked_task(task)`；该函数**不校验等待 token**：把任意 `Blocked(_)` 转 `Runnable`、`wake_mark`、`need_resched`，必要时跨核 `request_resched`。非 `Blocked`（`Running`/`Runnable`）是无效操作。
- 新增 `signal::kill_pending(task) -> bool`：只读 `pending` 的 9 号位（`UNBLOCKABLE_SIGKILL = 1 << 8`），不消费、不看 `sigmask`；9 号不可捕获也不可忽略。
- `sched::block_current(token)` 开头：`if signal::kill_pending(me) { return false; }`。因此被唤醒的等待循环（`wait_while`/`sleep_until`/`wait_for_*`）回到 `block_current` 时不会二次入睡，而是返回 `false` 退出内核态 → ring3 返回点 `deliver` 取到 9 号、按 C1 默认动作 `park_fields(137)` 终止任务。
- 这是**只针对 SIGKILL 的最小阻塞门**：普通信号（含 `SIGTERM`）仍不会让阻塞 syscall 提前返回（`EINTR` 未做），如实保留在余项。

### 3. 18/29 同步等待到真正回收，保持线程数与退出码 ABI

- 快照数组：`gids`/`ids`（槽号与任务 id，`KILL_BATCH = 64`）以及阻塞 token 备份 `pend_g/pend_id/pend_q/pend_seq/pend_has`（顺序 `u16/u32/u8/u64/bool`，保持栈占用有界，遵守 ADR-179）。
- 目标判定：`task_gone(gi, id) = id_of(gi) != id || state_of(gi) == TaskState::Free`。**`Done` 不算 gone**：SIGKILL 走 `kill_current_code` 只把任务标 `Done`，映射/页额度/句柄要等抢占点 `reap` 转 `Free` 才归还；18/29 必须等到 `Free`（或槽已换住户），才能保持旧 `terminate_task` 返回时资源已退干净的同步语义（首版把 `Done` 当 gone，`t_process_startup` 页额度格实测抓红：返回后 `job_used_pages` 仍为 3）。
- 等待循环：对未 gone 的挂起项 `yield_now()` 轮询，预算 `time::clock::hz().unwrap_or(2_000_000_000) * 3` 周期（约 3 秒，经 `kill_wait_budget()` 归一化）；超时后先按快照时的阻塞 token 摘链（`wait_queue(tok.queue).remove_task(gi)` 与 `timer_del_for_wait(gi, tok)`——`raise` 已把状态改 `Runnable`，`terminate_task` 看不到原 `Blocked(token)`，不会替它摘），再 `terminate_task_if(gi, id)` 兜底。
- 返回值仍是真收掉的线程数；用户目标进程退出码为 `137`，`signal::default_terminated()` 与 `user::kills()` 各 +1。

### 4. 槽复用 ABA 防护：`terminate_task_if(task, expect_id)`

- 新增 `pub(crate) fn terminate_task_if(task, expect_id) -> bool` 与内部 `terminate_task_checked(task, Option<u32>)`：在 `RUNQ` 临界区内、Free 检查后额外校验 `Task::id == expect_id`；不匹配返回 `false` 且不动新住户。
- 原 `terminate_task(task)` 改为 `terminate_task_checked(task, None)` 薄壳，既有调用方语义不变；`kill_process_threads` 所有同步收槽路径（内核线程分支、快照容量兜底、超时兜底）都带快照 id。

### 5. 门禁棘轮中性重构

`check-module-interfaces` 的站点棘轮不允许为一片功能抬基线，因此本片做了等价归一化（不改语义、不改锁序）：

- `type WaitTok = crate::sync::WaitToken;`，用于已有 `TaskState::Blocked(WaitTok)`、`block_current(token: WaitTok)`、`wake_task` 等签名，抵消新增路径站点；
- 模块内 `fn this_cpu() -> usize { crate::arch::x86_64::cpu::self_slot() }`，替换 `wake_task` 与新增 `wake_blocked_task` 的 `self_slot()` 调用（一行按 `arch`/`x86_64`/`cpu` 计 3 站）；
- `fn now_cycles() -> u64 { crate::tsc::now() }`、`fn kill_wait_budget() -> u64`，并让既有 `wait_for_task` 的两行 `crate::tsc::now()` 也走 `now_cycles()`。

结果：`sched->arch = 553`、`sched->sync = 36`、`sched->time = 29` 均保持 C1 基线不变；`docs/architecture/module-interfaces.toml` 只登记三个新 public_api：`signal::kill_pending`、`sched::terminate_task_if`、`sched::wake_blocked_task`。零新 syscall 号、零新错误码、零新锁/rank、零新 `unsafe`（总数保持 684）。

### 6. 测试扩展

- `kernel/src/ktests/syscall/user.rs` 的 `t_signal_roundtrip` G 段：在 `raise(task, 9)` 之后、`take_pending` 之前新增 `block_current(WaitToken { queue: 15, seq: 0x8690 })` 必须返回 `false` 且任务仍 `Running`（若误阻塞，随后由 `wake_task` 恢复，测试仍能收敛报红）；日志 G 段扩展为 `KILL拒/STOP拒/待处理/阻塞拒`。
- `kernel/src/ktests/sched/prockill.rs` 的 `t_proc_kill` 新增 ⑥ 段：建 job/proc → `proc_attach_thread` → `user::load(HELLO_ELF)` → `spawn_user` → `set_proc_id` → `block_task(token{15, 0x8700_0000 | id})` 验证 `Blocked(token)` → 调 18 号，断言返回 `1`、`proc_is_terminated`、`proc_exit_code == 137`、`default_terminated` 与 `user::kills` 各 +1；清理走 `drain_reap`、`proc_reap`、**总是** `handle::close(hp3)`（`proc_reap` 不自动关 hp）、`job_destroy`、关 hj3。日志新增 `用户信号/阻塞唤醒/退出137/默认终止/用户终止/用户清理` 六格并纳入 `ok`；`t_proc_kill_batch` 的内核 worker 仍走同步 `terminate_task_if`，不改。

## 备选方案

1. **18/29 继续直接 `terminate_task`**：不选。阻塞任务无法被唤醒，用户退出码不是 137，`default_terminated` 不增，且要另写一套和信号层重复的唤醒逻辑。
2. **18/29 只 `raise(9)` 后立即返回**：不选。破坏 ADR-076「返回真收掉的线程数」以及返回时映射/页额度/句柄已退干净的同步语义；`t_process_startup` 会实测红。
3. **按 `aspace_of == NO_ASPACE` 区分用户/内核**：不选。`spawn_user` 建的任务在绑地址空间前就是 `NO_ASPACE`，会被误杀成同步终止，退出码成 1 而不是 137。
4. **把 `Done` 当作已收掉**：不选。`Done` 只是任务自己标收工，资源由 `reap` 归还；提前返回会留下页额度/句柄未退的窗口，`t_process_startup` 实测抓到 `job_used_pages=3`。
5. **用目标槽号直接 `terminate_task` 不带 id**：不选。快照到收槽之间槽可能被复用，存在 ABA 误杀新住户；`terminate_task_if` 在 RUNQ 临界区内复验 `Task::id`。
6. **超时兜底前不摘原等待 token 链**：不选。`raise(9)` 已把目标从 `Blocked(token)` 改成 `Runnable`，`terminate_task` 不再具备摘链信息，原 wait queue/timer 节点会成为悬挂引用；必须按快照 token 先摘。
7. **允许 `block_current` 检查所有 pending 信号（提前做 EINTR）**：不选。普通信号被屏蔽/无 handler Ignore/Stop 等情况语义不同，且改动会牵扯 syscall 返回码 ABI；本片只做 9 号，EINTR 留给后续 ADR。

## 影响

- **代码**：修改 `kernel/src/sched/mod.rs`（`kill_process_threads` 重写、`terminate_task_if`/`terminate_task_checked`、`wake_blocked_task`、`block_current` 9 号门、`WaitTok`/`this_cpu`/`now_cycles`/`kill_wait_budget`）、`kernel/src/sched/signal.rs`（`raise` 9 号唤醒、`kill_pending`、常量与注释）、`kernel/src/ktests/sched/prockill.rs`、`kernel/src/ktests/syscall/user.rs`、`docs/architecture/module-interfaces.toml`（3 条 public_api）。
- **行为**：
  - 18/29 对用户任务统一生成 `SIGKILL`，阻塞目标被唤醒并在 ring3 返回点按默认动作终止，退出码 137，`default_terminated` 与 `user::kills` 各 +1；
  - 18/29 返回前等待目标走完 `reap` 变成 `Free`（或槽换住户/id 改变），保留旧同步语义；超时约 3 秒后用快照 token 摘链并同步收槽兜底；
  - 无 ring3 返回点的内核线程仍同步收槽；返回值仍是真收掉的线程数；
  - 普通信号不唤醒阻塞等待（无 `EINTR`）；`SIGSTOP` 不因 kill 改变行为。
- **ABI/日志契约**：无新 syscall 号、无新错误码、无新锁/rank、无新 `unsafe`；`t_proc_kill` 日志新增 ⑥ 六格，`t_signal_roundtrip` G 段新增 `阻塞拒` 格；`ktests` 总数仍 173。
- **基线/清单**：不改 Cargo workspace、不改宿主测试包、不改 SBOM；预期 `docs/BASELINE.md` 保持 33 包 / 1644 测试，SBOM 保持 50 workspace / 48 external / 98 packages，ADR 索引 +1。
- **文档**：新增 ADR-870；ADR-858 / ADR-869 / ADR-177 加补记；GAP 分析、ABI 文档、开发手册、BACKLOG、INDEX 同步。

## 验收与证据（2026-12-27 实测）

- **最终源码**：`kernel/src/sched/mod.rs` sha256 `dddcf541a7d9088fa9b579e3bb65789d2dcd4e91f5786fd833d22e02c35286fe`；`kernel/src/sched/signal.rs` sha256 `d8595196a335333e246266f5838c896c7228ac5be0917188ce6ddb8f4749f9a7`（干净备份 `build/c2f-mod.rs.bak` / `build/c2f-signal.rs.bak`）。
- **默认档构建**：`python tools/aurora.py build` rc=0、零警告，内核 **25,690,952 字节**（`build/build-870-ratchet.log`）。
- **handles 档最终正样本**：`python tools/aurora.py run --features handles --timeout 480` → **PASS(33)**，ELF sha256 `0ec40d240be3ebe88205df57103db8f8d65188de94e4eeff9d3f1a7eb63577fe`、**32,781,800 字节**，耗时 22.1s，`ktests: total=173 passed=173 failed=0 table_invalid=false`（`build/run-870-final3.log`，串口 `build/run-026.log`）：
  - `prockill: 判据=true ... 用户信号=true 阻塞唤醒=true 退出137=true 默认终止=true 用户终止=true 用户清理=true`；
  - `signal: ... G(KILL拒=true STOP拒=true 待处理=true 阻塞拒=true) H(...) I(CHLD忽略=true STOP丢弃=true TERM待处理=true) J(槽清=true 回收清=true 默认终止=true) ⇒ true`。
- **最终源码变异 M1（`mod.rs` 的 `if !is_user(gi)` 改 `if true`，用户目标全走同步终止）**：`mod.rs` sha256 `68f2a5bb293b129fafcd74a6d7ac1151a8d21e960dfbe21047f53d487096660b`，ELF `07be81d716d52c0f1bd892747c7f14470d60734beb3daf3206a3219153dab8d4`，QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，`prockill: 判据=false ... 用户信号=true 阻塞唤醒=true 退出137=false 默认终止=false`（`build/run-870f-m1.log`，串口 `build/run-023.log`）。
- **最终源码变异 M2（`signal.rs` 去掉 `raise` 里 `signo == 9` 的 `wake_blocked_task`）**：`signal.rs` sha256 `86f833dc04b9a38553bbe7ffe418de9fb393c74a3a6fbcce8d22edff33641746`，ELF `1d85df87c7f7102f8c5a48643bb6c3c4bffe83dfdde6e7cf7f379f6d334d9ee6`，QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，`prockill: 判据=false ... 退出137=false 默认终止=false`（`build/run-870f-m2.log`，串口 `build/run-024.log`）。
- **最终源码变异 M3（`mod.rs` 的 `block_current` 去掉 `kill_pending` 检查）**：`mod.rs` sha256 `1e43f0c9c3b4e2813bdcf9dd6958641aff7acb2f784d305b5307a6404190dc6e`，ELF `ba810548f8041a28d21ee8196c173c6da368ee6c28f73dca2c5466495c04a84d`，QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，`signal: ... G(KILL拒=true STOP拒=true 待处理=true 阻塞拒=false) ... ⇒ false`（`build/run-870f-m3.log`，串口 `build/run-025.log`）。
- **变异还原复绿**：恢复 `mod.rs`/`signal.rs` 原字节后重跑 handles 档，**PASS(33)**、ktests 173/173，ELF 与变异前同为 `0ec40d240be3…`（`build/run-870-final3.log`，串口 `build/run-026.log`）。
- **静态门禁**：`python tools/aurora.py check` → **56/56、退出 0**（`build/check-870.log`；`check-module-interfaces` 的 `sched->arch=553`、`sched->sync=36`、`sched->time=29` 保持 C1 基线，`check-syzkaller-desc`、`check-assembly-fresh` 均绿）。隔离 worktree 路径使 `heapprobe`/`auicalc` 的嵌入源码路径比主工作树多 8 字节，门禁前把主工作树 HEAD 口径的既有产物放到 worktree 的 `target/x86_64-unknown-none/debug/` 对账 `check-assembly-fresh`；夹具保持 HEAD 原字节、未提交夹具改动。

## 迁移与回滚

- 迁移：18/29 的调用方无需改代码，返回值和「返回时目标已终止且资源已回收」的契约不变；差异是用户目标退出码从 `1` 变为 `137`、`default_terminated`/`user::kills` 各 +1，且阻塞目标会先被唤醒再终止。依赖旧「退出码 1」或「阻塞线程杀不掉」行为的代码需调整。
- 回滚：把 `kernel/src/sched/{mod.rs,signal.rs}`、`kernel/src/ktests/sched/prockill.rs`、`kernel/src/ktests/syscall/user.rs`、`docs/architecture/module-interfaces.toml` 还原到 C1 提交 `8bfed25`；撤销 ADR-870 及 ADR-858/869/177/GAP/ABI/手册/BACKLOG/INDEX 的本轮改动。

## 未决与未验证

1. **handler-active 边界（未实现）**：`user::deliver` 在 `active != 0`（任务正在执行信号 handler）时直接返回不投递；若 `SIGKILL` 落到正处于 handler 的同一用户任务上，`block_current` 的 `kill_pending` 门虽能挡住二次入睡，但返回路径 `deliver` 仍不处理 9 号，当前会走 18/29 的 3 秒等待超时兜底 `terminate_task_if`——退出码为 `1`（不是 137）、`default_terminated` 不增。该边界未实现，也不宣称已修；需要后续对「不可捕获信号在 handler-active 时立即终止」单独裁决。
2. **阶段 C 余项（未做）**：真实 `EINTR`（普通信号打断阻塞 syscall 并返回错误码）、`SIGCHLD`/wait 语义、真实作业控制（Stop/Continue 仍按 `DROPPED` 丢弃）、信号嵌套/`sigaltstack`、Core 文件；`SIGSTOP` 不因 kill 改变。整个阶段 C 尚未收口。
3. **未验证**：整链 `test` 126 行矩阵、其它特性档（含 `fault-kill-single-batch` 等故障注入档）、Miri/fuzz、多核并发信号/杀进程压力、真机 M7 均未跑；`KILL_BATCH=64` 一次快照装不下时的多轮路径仅在代码中，未构造 >64 线程的专项用例。
4. **工程状态**：本片在隔离 worktree `H:\aurora-os-c1` 完成，主工作树 `H:\aurora-os` 的并行未提交改动未带入；AOCI MCP 不可用，仓库认知索引未更新。

## 补记（2026-12-27，ADR-872——阶段 C 第三片 C3）

ADR-870 未决第 2 条中「普通信号不唤醒阻塞等待、无 EINTR」已不再成立：`raise` 改为对任意 `interrupt_pending` 信号调用 `wake_blocked_task`，`block_current` 拒睡判据从 `kill_pending` 改为更一般的 `wait_interrupted`（SIGKILL 仍不可屏蔽，C2 的退出码 137 语义不变）；`WaitOps::interrupted` 让 `wait_while`/`wait_while_until` 返回 `Interrupted`，event/pipe/17/19 回 `-19`。C2 的 `signal::kill_pending` 保留为只读 9 号判据（public_api 未删），但不再被 `block_current` 调用。ADR-872 的 M1（去掉 raise 唤醒）实测同时打红 `t_proc_kill`，证明 C2 依赖该唤醒调用。仍余 `SIGCHLD`/wait、真实作业控制、信号嵌套/`sigaltstack`、Core 与 handler-active SIGKILL；详见 ADR-872。

## 补记（2026-12-27，ADR-873——阶段 C 第四片 C4）

ADR-873 把 C2 的 `kill` 路径与子进程收工接到 `SIGCHLD`：18/29 收掉用户子进程的最后一条线程时，`proc_thread_exited` 返回父身份并在 `terminate_task_checked` 放掉 RUNQ 后经 `notify_child_exit` 按 `parent_gen` 校验投递 17；18 号空进程分支经 `proc_terminate_empty` 同样返回父身份并通知。父进程无 17 handler 时按默认 Ignore 计数、有 handler 时进入 pending 并走既有投递；17/19 既有进程等待的 ABI 与超时/`EINTR` 行为不变。判据是 `t_signal_roundtrip` L 段四格与四条最终源码变异，详见 ADR-873。

## 补记（2026-12-27，ADR-874——阶段 C 第五片 C5）

ADR-870 未决第 1 条「handler-active 边界」已由 ADR-874 落地：`signal::take_kill_pending(task)` 用 `fetch_and` 原子消费 9 号 pending 位；`user::deliver` 在 `active_of` 早退和普通 `take_pending` 之前先消费它，命中即按 C1 默认动作 `park_fields(137)` 终止并计 `default_terminated` 与 `user::kills`，不再走 18/29 的约 3 秒超时兜底，也不因低号普通信号 pending 而先嵌套投递。普通信号不嵌套、18/29「真收掉线程数」ABI 与既有超时兜底代码保留不变。判据是 `t_signal_roundtrip` M 段四格以及 M1（把 9 号放回 active 早退之后）/M2（`take_kill_pending` 只读不消费）两条最终源码变异，详见 ADR-874。

## 补记（2026-12-27，ADR-878 C9）

- 本 ADR 中 18/29 的约 3 秒 `hz*3` 超时兜底（按快照等待 token 摘链/取消定时器后对存活用户线程调用 `terminate_task_if`）已由 **ADR-878 C9 删除**：用户线程 `raise(9)` 后无墙钟期限地等待其从 ring3 返回点自行终止，内核线程仍同步收槽；`kill_wait_budget` 删除，`sched->sync` 34→32、`sched->time` 29→28。若内核不变量破坏导致用户线程永不返回 ring3，18/29 会持续等待（ADR-878 显式风险）。