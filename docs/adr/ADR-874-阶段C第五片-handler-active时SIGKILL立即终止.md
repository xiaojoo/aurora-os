# ADR-874：阶段 C 第五片——handler-active 时 SIGKILL 立即终止

状态：提议（草案，2026-12-27；阶段 C 第五片 C5 已实施并实测，阶段 C 余项未做）

关联：ADR-858（阶段 C 路线：信号屏蔽、kill 走信号、`EINTR`、`SIGCHLD`/wait）、ADR-869（C1：默认动作表、不可捕获语义、槽状态清理）、ADR-870（C2：18/29 kill 走 SIGKILL 与阻塞唤醒、handler-active 边界未决）、ADR-872（C3：`EINTR` 与普通信号唤醒阻塞）、ADR-873（C4：`SIGCHLD` 子进程收工通知）、ADR-177（信号族 67/68/69）、ADR-044（模块接口站点棘轮）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/design/user-abi-capability.md`、`docs/Aurora OS 开发手册（企业级）V1.2.md`、`docs/architecture/module-interfaces.toml`、`BACKLOG.md`

---

## 背景

C1–C4 已把默认动作表、18/29 `kill` 走 `SIGKILL`、普通信号唤醒阻塞与 `EINTR`、`SIGCHLD` 子进程收工通知接通后，阶段 C 仍有一个 `SIGKILL` 语义缺口：

1. `kernel/src/sched/user.rs::deliver` 开头先判断 `signal::active_of(task) != 0` 并直接 `return false`（信号不嵌套）。因此当任务正在执行信号 handler（`active != 0`）时，挂到该任务的 `SIGKILL`(9) 无法走默认动作终止，只能等 18/29 的 `kill_process_threads` 约 3 秒预算超时后用 `terminate_task_if` 兜底：退出码变成 1（而不是 `128+9=137`），且不增 `default_terminated`，与 Linux「SIGKILL 不可捕获、不可屏蔽、立即终止」的语义不符。
2. 即使把 9 号检查放到 `active_of` 早退之前，若仍走 `take_pending`（按最低位取可投递信号），当同一任务同时挂着低号普通信号（例如 10 号 handler）与 9 号 pending 时，可能先取走低号普通信号并嵌套投递，同样违背 `SIGKILL` 优先级。
3. `signal::kill_pending` 只是只读判据，供 `block_current`/`interrupt_pending` 使用，没有「原子消费 9 号位且只摘 9 号位」的接口。

本片只做「ring3 返回路径在 `deliver` 最前面先原子取走 `SIGKILL` 位，立即按默认动作终止（退出码 137、`default_terminated` 与 `user::kills` 各 +1、不增 `delivered`）；普通信号不嵌套的既有语义保持不变」；真实作业控制、信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码、`sys_event_wait` 有限超时单位缺陷仍不在本片。

## 决策

### 1. 新增原子消费接口 `signal::take_kill_pending`

- `kernel/src/sched/signal.rs` 新增：
  - `pub fn take_kill_pending(task: usize) -> bool`：用 `pending.fetch_and(!UNBLOCKABLE_SIGKILL, Ordering::AcqRel)` 原子摘掉 9 号 pending 位，返回摘除前是否置位。不看屏蔽字（9 号按 `UNBLOCKABLE` 不可屏蔽），也不碰其它待处理位。
  - 保留既有只读 `kill_pending` 不删，避免改动 `public_api` 已有条目。
- `docs/architecture/module-interfaces.toml` 的 `sched` 模块 `public_api` 增加 `"signal::take_kill_pending"`。
- 不新增 syscall 号、错误码、锁或 rank；`sched->memory` 保持 265。

### 2. `deliver` 的优先级顺序

- `kernel/src/sched/user.rs::deliver` 在 `task` 边界检查之后、`active_of` 早退与普通 `take_pending` 之前插入：

  1. 调 `signal::take_kill_pending(task)`；返回 `true` 时执行 `signal::note_default_terminated()`，再调 `park_fields(&mut frame.rip, &mut frame.rflags, exit_code(9))` 并返回 `true`；
  2. 之后才检查 `active_of(task) != 0`（不嵌套早退）；
  3. 之后才走普通 `take_pending(task)` 与既有 handler 投递/默认动作分支。

- `exit_code(9)` 复用 C1 `sigdefault` 的 `128+signo`，即 137；`park_fields` 仍走 `KILLS.fetch_add(1)`、`kill_current_code(137)`、立重调度牌、出口 rip 指向 trampoline 的既有收尾链。
- 只摘 9 号位：若同时还有低号普通信号（如 10 号）pending，它不会被本次投递取走，也不会嵌套投递；任务进入 `Done` 后由既有 reap 的 `clear_task` 统一清掉其余 pending/handler/mask。
- 更新 `deliver` 文档注释：原「`active == 0` 调用前提」改为「不嵌套；唯一例外是 SIGKILL 先按默认动作终止」。`trap.rs` 的 ring3 返回路径无需改动（每次 ring3 返回都调用 `deliver`，包括定时器抢占返回与 syscall 返回）。

### 3. 既有边界不变

- 18/29 `kill_process_threads` 仍快照任务、`signal::raise(9)`、等待 `Free`/槽换住户，保持「真收掉线程数」ABI；handler-active 时不再依赖其约 3 秒超时兜底，但 175 号阻塞/超时兜底代码保留用于其它无法回到 ring3 的异常场景。
- 18/29 对无 ring3 返回点的内部内核线程仍同步 `terminate_task_if(gi, id)`；2 号、29 号发送信号给其它任务的权限/句柄校验与既有错误码不变。
- 普通信号仍不嵌套：`active_of(task) != 0` 且没有 9 号 pending 时，`deliver` 返回 `false`，pending/active 原样保留。
- 不新增 `unsafe`、全局表或动态分配；unsafe 总数保持 684。

### 4. 测试扩展与日志契约

- `kernel/src/ktests/syscall/user.rs` 的 `t_signal_roundtrip` 新增 M 段（不新增 ktest 行，handles/pipe 总行数保持 173/177）：
  - M0 原子消费接口：对当前测试任务 `signal::raise(task, 9)` 后第一次 `take_kill_pending` 为 `true`、第二次为 `false`、`kill_pending` 归 `false`。
  - M1 handler-active 立即终止：装载 `HELLO_ELF` 并 `spawn_user` 得到用户任务 `t_m`；先 `sigaction(t_m, 10, 0x1000_9200)`、`raise(t_m, 10)` 挂低号普通信号，再 `set_active(t_m, 11)` 模拟正在执行 handler，最后 `raise(t_m, 9)`；在 `apic::with_interrupts` 内等待 `state_of(t_m) == Free`（预算 10 秒）。断言：任务变 `Free` 并完成 reap、`active_of(t_m)==0`、`handler_of(t_m,10)==0`、`take_pending(t_m)==0`、`default_terminated == +1`、`delivered == +0`、`user::kills == +1`。若走旧 active 早退会一直不终止直至预算耗尽（M1 变异变红）；若先投递 10 号普通信号会增 `delivered` 且不增 `default_terminated`。
  - 日志在 `signal:` 行新增 `M(9号位={} handler活={} 终止={} 不投递={})` 四格并纳入 `ok`。
- `tools/syzkaller/aurora_numbers.txt` 由 `tools/gen_syzkaller_numbers.py` 重生成：刷新 `kernel/src/sched/user.rs` 哈希头，条目仍 96 条（未新增 syscall 号）。

## 备选方案

1. **在 `deliver` 里先调用只读 `kill_pending`、终止前不消费 pending 位**：不选。任务进入 `Done` 后虽会由 reap 的 `clear_task` 清 pending，但 `deliver` 可能因抢占/重入被多次调用，且返回值与位清理不再是单个原子动作；`take_kill_pending` 用一次 `fetch_and` 明确消费 9 号位，M0/M2 变异正是抓「只读不消费」。
2. **先 `take_pending` 再判断 9 号**：不选。`take_pending` 按最低位优先，同挂 10 号与 9 号时会先取走 10 号并嵌套投递 handler，违背 SIGKILL 优先级。
3. **在 `active_of` 早退之后再检查 9 号**：不选。这正是本片要修的旧缺陷——handler-active 时无法终止，只能等 18/29 的 3 秒超时兜底（M1 变异）。
4. **允许所有信号在 handler-active 时嵌套投递**：不选。嵌套需要在用户栈叠多份信号帧、处理 `active` 栈与返回链，超出本片范围；本片只为不可捕获的 SIGKILL 开出立即终止例外，普通信号不嵌套语义不变。
5. **给 SIGKILL 单独加一个系统调用或新的错误码**：不选。Linux 语义只要求 SIGKILL 不可捕获不可屏蔽并终止进程，不需要新 ABI；复用既有 18/29 与 ring3 返回投递点即可。

## 影响

- **代码**：修改 `kernel/src/sched/signal.rs`（新增 `take_kill_pending`）、`kernel/src/sched/user.rs`（`deliver` 最前面消费 SIGKILL 并 `park_fields(137)`，更新文档注释）、`kernel/src/ktests/syscall/user.rs`（M 段三格/四格与 M0 原子消费判据）、`docs/architecture/module-interfaces.toml`（`signal::take_kill_pending`）、`tools/syzkaller/aurora_numbers.txt`（哈希刷新）。
- **行为**：
  - 任务正在信号 handler 中（`active != 0`）时收到或已挂着 `SIGKILL`(9)，在下一个 ring3 返回点立即按默认动作终止：退出码 137、`default_terminated` +1、`user::kills` +1、不增 `delivered`，不再等 18/29 的 3 秒超时兜底；
  - 同时挂着低号普通信号与 9 号时优先消费 9 号并终止，不嵌套投递普通信号；其余 pending 留在位图上直至 reap `clear_task`；
  - 没有 9 号 pending 的 handler-active 任务仍不嵌套投递普通信号；普通信号发送/阻塞唤醒/`EINTR`/`SIGCHLD` 既有语义不变；不新增 syscall/错误码/锁/rank/unsafe。
- **ABI/日志契约**：无新 syscall 号与错误码；`t_signal_roundtrip` 日志新增 M 段四格；ktests 总数保持 handles 173、pipe 177；`signal::take_kill_pending` 新增 public_api。
- **基线/清单**：`sched->memory` 保持 265；`sched->arch`/`sched->sync`/`sched->time` 不变；零新锁/rank/unsafe（unsafe 总数保持 684）；不改 Cargo workspace/宿主测试/SBOM/包数；ADR 索引 +1。
- **文档**：新增 ADR-874；ADR-858/869/870/872/873/177 加 C5 补记；GAP 分析、ABI 文档、开发手册、BACKLOG、INDEX 同步。

## 验收与证据（2026-12-27 实测）

- **最终源码**：`kernel/src/sched/user.rs` sha256 `b632382c106d951cf56e1894b5231baba2822c40e7e40d2a538500802801e4ab`；`kernel/src/sched/signal.rs` `9d341b1f436171acd7f74fe4069dcf18ac2390cb8f815f05b1620e93983d919a`；`kernel/src/ktests/syscall/user.rs` `491882be398a5035e3691bf5b22a8a517b48a7832afe1f6ef030cf7567ec633e`。
- **默认档构建**：`python tools/aurora.py build` rc=0、零警告，内核 **26,009,392 字节**（`build/build-874-default-final.log`）。
- **handles 档最终正样本**：`python tools/aurora.py run --features handles --timeout 480` → **PASS(33)**，ELF sha256 `5ae4cca6082e37f145e257848434e40149918643a6bb763823496971c3304ade`、**33,198,880 字节**，耗时 22.3s，`ktests: total=173 passed=173 failed=0 table_invalid=false`（`build/run-874-handles-final.log`，串口 `build/run-050.log`）：
  - `signal: ... L(handler投递=true 多线程一次=true 空进程=true 世代拒=true) J(槽清=true 回收清=true 默认终止=true) M(9号位=true handler活=true 终止=true 不投递=true) ⇒ true`。
- **pipe 档最终正样本**：`python tools/aurora.py run --features pipe --timeout 480` → **PASS(33)**，ELF sha256 `30b798dbefc45ee641bba042fcce94fa86a02945caa7b3f6feaf6ec537391fcb`、**33,529,664 字节**，耗时 22.8s，`ktests: total=177 passed=177 failed=0 table_invalid=false`，`signal:` 行 M 四格全 true（`build/run-874-pipe.log`，串口 `build/run-051.log`）。
- **最终源码变异 M1（`kernel/src/sched/user.rs::deliver` 把 9 号消费块放回 `active_of` 早退之后；ELF `3582389c7e806f34c54800b67045406764fd7c52a402a56c4a28a1f103e4e444`、33,199,112 字节）**：QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，M 段 `9号位=true handler活=false 终止=false 不投递=true`（`build/run-874-m1.log` / 串口 `build/run-048.log`）。
- **最终源码变异 M2（`kernel/src/sched/signal.rs::take_kill_pending` 改成只读 `kill_pending(task)` 不消费 9 号位；ELF `1d861a882ee080719785ca015f610c692046ed8e968a77eeb8dc92dafc5e02be`、33,198,656 字节）**：QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，M 段 `9号位=false handler活=false 终止=true 不投递=true`（`build/run-874-m2.log` / 串口 `build/run-049.log`）。
- **还原复绿**：两个被变异文件从备份逐字节还原并核对 sha256 与最终源码一致、刷新 mtime 后重跑 handles/pipe 均 PASS(33)，handles 最终 ELF 为 `5ae4cca6082e…`（`build/run-874-handles-final.log` / 串口 `build/run-050.log`）。
- **静态门禁**：`python tools/aurora.py check` → **56/56、退出 0**（`build/check-874-final.log`；`check-module-interfaces`、`check-syzkaller-desc`、`check-interface-change`、`check-assembly-fresh` 均绿）。

## 迁移与回滚

- 迁移：依赖「handler-active 时 SIGKILL 要等 3 秒超时兜底、退出码 1」的测试或代码需改为期望立即终止、退出码 137 且 `default_terminated` +1；handler-active 普通信号仍不嵌套。`deliver` 的 `active` 早退现在只对非 9 号信号成立。
- 回滚：把 `kernel/src/sched/{signal.rs,user.rs}`、`kernel/src/ktests/syscall/user.rs`、`docs/architecture/module-interfaces.toml`、`tools/syzkaller/aurora_numbers.txt` 还原到 C4 提交 `dd2e7961`；撤销 ADR-874 及 ADR-858/869/870/872/873/177/GAP/ABI/手册/BACKLOG/INDEX 的本轮改动。

## 未决与未验证

1. **阶段 C 余项（未做）**：真实作业控制（`SIGSTOP`/`SIGCONT` 仍按 `DROPPED` 丢弃，没有真正停住/继续任务状态）；信号嵌套/`sigaltstack`；Core 文件（`Action::Core` 仍按终止处理但不写 core）；`SIGCHLD` 无 `siginfo`/子 pid/退出码，多线程父进程目标线程选择为近似实现；`sys_event_wait` 有限超时用微秒 deadline 而 timer wheel 按 TSC cycles 比较的既有缺陷未修（见 ADR-872 未决）。
2. **18/29 超时兜底仍保留**：`kill_process_threads` 的约 3 秒预算与按快照 token 摘链兜底未删除；handler-active 不再需要它，但内核任务或不返回 ring3 的异常路径仍可能走到。若未来要把兜底改成错误返回，需另立 ADR 评估 18/29 ABI。
3. **非嵌套边界未扩展**：本片只对 SIGKILL 开例外，普通信号在 handler-active 时仍保留 pending 且不投递；因此「handler 中收到普通信号」要等 handler 返回（`SIGRETURN` 清 active）后的返回点才可能投递，未实现 Linux 级别的可嵌套 handler 栈。
4. **未验证**：整链 `test` 126 行矩阵、其它特性档（含 `fault-kill-single-batch`）、Miri/fuzz、>64 线程多批快照、多核并发 handler-active SIGKILL 压力、真机 M7；handler-active SIGKILL 仅由内核 ktest M 段合成/用户任务验证，未跑用户态 ELF 冒烟。
5. **工程状态**：本片在隔离 worktree `H:\aurora-os-c1` 完成（基线 C4 提交 `dd2e7961`），主工作树 `H:\aurora-os` 的并行未提交改动未带入；AOCI MCP 在本会话不可用，仓库认知索引未更新。

## 补记（2026-12-27，ADR-875——阶段 C 第六片 C6）

本 ADR 未决第 1 条中的「`sys_event_wait` 有限超时用微秒 deadline 而 timer wheel 按 TSC cycles 比较的既有缺陷」已由 ADR-875 修复：`sched/user.rs` 复用既有 `wait_cycles`（唯一 `clock::hz()` 站点）向上取整换算成 TSC cycles，新增私有 `event_wait_deadline(timeout_ms)` 加 `tsc::now()` 得绝对截止点；未标定仍立即返回 `0`，溢出按 `u64::MAX` 保持无限等待；`t_signal_roundtrip` K 段新增 K3 有限超时回归并证红旧口径。C5 的 handler-active SIGKILL 立即终止、普通信号不嵌套与 18/29 既有 ABI 不变；阶段 C 余项（真实作业控制、信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程父进程目标线程选择、18/29 超时兜底）仍未做。判据与变异详见 ADR-875。
## 补记（2026-12-27，ADR-876——阶段 C 第七片 C7）

本 ADR 未决第 1 条中的真实作业控制已由 ADR-876 落地最小信号层状态机：默认 Stop 停进 `Blocked(STOP_TOKEN)`、SIGCONT 清 Stop 位并唤醒停止态目标；停止态任务遇到默认致命动作（含 SIGKILL）仍由 `wake_blocked_task` 放回 `Runnable`，用户任务在 ring3 返回点由本 ADR 的 `deliver` 9 号前置消费立即终止不变；普通信号在 handler-active 时仍不嵌套。18/29 约 3 秒超时兜底、信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码与多线程目标选择仍未做。详见 ADR-876。

## 补记（2026-12-27，ADR-877——阶段 C 第八片 C8）

本 ADR 中「普通信号在 handler-active 时不嵌套」自 ADR-877 C8 起被取代：`user::deliver` 移除 `active_of != 0` 早退，允许普通信号嵌套投递（224 B v2 帧内嵌保存每层 active/mask，`sigreturn` 恢复）；`SIGKILL` 9 号位仍排在最前，由 `take_kill_pending` 原子消费并立即按 `exit_code(9)=137` 终止，不因嵌套或低号普通信号 pending 而改变，18/29 约 3 秒超时兜底仍只留给无法返回 ring3 的异常路径。仍不做 Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程目标精确选择与完整 `siginfo_t`/`ucontext_t`/`SA_RESTORER`；详见 ADR-877。
## 补记（2026-12-27，ADR-878 C9）

- 本 ADR 提到的 18/29 约 3 秒超时兜底已由 **ADR-878 C9 整体删除**；handler-active SIGKILL 立即终止语义不变，仍由 `deliver` 最先调用 `take_kill_pending` 执行 `park_fields(137)`。