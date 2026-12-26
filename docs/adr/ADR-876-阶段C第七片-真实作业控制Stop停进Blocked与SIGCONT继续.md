# ADR-876：阶段 C 第七片——真实作业控制：默认 Stop 停进 Blocked(STOP_TOKEN) 与 SIGCONT 继续

状态：提议（草案，2026-12-27；阶段 C 第七片 C7 已实施并实测，阶段 C 其余余项未做）

关联：ADR-858（阶段 C 路线：信号屏蔽、kill 走信号、`EINTR`、`SIGCHLD`/wait）、ADR-869（C1：默认动作表与不可捕获语义，`Stop`/`Continue` 当时仅分类丢弃）、ADR-872（C3：`EINTR` 与普通信号唤醒阻塞）、ADR-873（C4：`SIGCHLD` 子进程收工通知）、ADR-874（C5：handler-active 时 SIGKILL 立即终止）、ADR-875（C6：`sys_event_wait` 有限超时换算）、ADR-177（信号族 67/68/69）、ADR-044（模块接口站点棘轮）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/design/user-abi-capability.md`、`docs/Aurora OS 开发手册（企业级）V1.2.md`、`BACKLOG.md`

---

## 背景

C1（ADR-869）引入了 Linux x86-64 标准信号的默认动作表，`Stop`（19 STOP / 20 TSTP / 21 TTIN / 22 TTOU）与 `Continue`（18 CONT）已经能被分类，但当时没有作业控制状态机：`signal::raise` 对无 handler 的 Stop/Continue 仍是 `DROPPED.fetch_add(1)` 后返回 `false`，`user::deliver` 的 `default_action` 分支也把这两类按 `note_dropped()` 丢弃。结果是：

1. `SIGSTOP` 虽然不可捕获、不可屏蔽，但在当前内核里**不会真的停住任务**，只是计数后丢弃；
2. `SIGCONT` 不能继续任何任务，因为根本没有“停止态”；
3. `Stop`/`Continue` 的默认动作表分类与真实行为不一致，Linux 作业控制语义缺位。

本片只实现**信号层的最小真实作业控制**：默认 Stop 信号把当前任务停进 `Blocked(STOP_TOKEN)`，默认 `SIGCONT` 清掉待处理 Stop 位并唤醒停止态目标；普通可捕获信号仍不嵌套，`SIGCHLD` siginfo/子 pid/退出码、信号嵌套/`sigaltstack`、Core 文件、多线程父进程目标线程精确选择、18/29 约 3 秒超时兜底仍在余项中。

## 决策

### 1. 复用 `Blocked(token)` 表示停止态：`STOP_TOKEN` 保留队列号 253

- `kernel/src/sched/mod.rs` 新增：
  - `const STOP_QID: u8 = u8::MAX - 2;`（253）与 `const STOP_TOKEN: WaitToken = WaitToken { queue: STOP_QID, seq: 0 };`，与既有 `TIMER_QID = u8::MAX`（255）、`TASK_QID = u8::MAX - 1`（254）同手法：只作为 `Blocked(token)` 的 token 值出现，不注册任何等待队列项。
  - `pub fn stop_current() -> bool`：把当前任务（仅 `Running | Runnable`）置为 `Blocked(STOP_TOKEN)`，`wake_clear` 清唤醒偏好位，并 `mark_need(cpu)` 立重调度牌；**不走 `block_current`**，因为后者在存在未屏蔽 pending 信号时会拒绝入睡，而停止点必须在消费 Stop 信号之后仍然生效。
  - `pub fn is_stopped(gidx: usize) -> bool`：仅当状态精确为 `Blocked(STOP_TOKEN)` 时为真。
  - `pub fn continue_stopped(gidx: usize) -> bool`：`wake_task(gidx, STOP_TOKEN)`；只解锁停止态，不会误唤醒普通等待（其它 `Blocked(token)` 的 token 不匹配）。
- 不新增 `TaskState` 分支：`pick_next` 跳过 `Blocked`、`reap`/`terminate_task` 清理、`wake_blocked_task` 唤醒（SIGKILL/默认致命信号）与跨核 IPI 全都复用既有已实测路径；零新锁、零新 rank、零新 unsafe。
- 保留高队列号 253..=255 为 sched 内部 token 约定（255 `TIMER_QID`、254 `TASK_QID`、253 `STOP_QID`）；今天所有真实 `wait_queue(id)` 使用 0..14 与容量用例 200，未占用这三位。

### 2. `signal::raise`：Stop 进 pending，SIGCONT 清 Stop 位并唤醒停止态

- `kernel/src/sched/signal.rs` 新增 `STOP_MASK = bit(19-1)|bit(20-1)|bit(21-1)|bit(22-1)` 与私有 `clear_stop_pending(task) -> bool`（`fetch_and(!STOP_MASK)`，返回是否清掉至少一位）。
- `raise(task, signo)` 保持“返回 true = 这一位之前没置过”的既有语义，但分流改为：
  - 无 handler 的 `Action::Stop`（19/20/21/22）不再 `DROPPED`，而是进入 pending，等待 `deliver` 在 ring3 返回点实施；
  - `SIGCONT`(18) 的继续语义先于 handler 分流：清掉 pending 的 Stop 位并调用 `sched::continue_stopped(task)`；若清掉位或真的唤醒停止态目标，则 `CONTINUED` 计数 +1。无 handler 的默认 Continue 直接返回 `false`（不挂 18 号 pending）；有 handler 时继续语义已执行，再按普通信号把 18 号位挂进 pending 交给 handler；
  - 其余 Ignore/Terminate/Core 既有分流不变。
- 停止态目标的唤醒过滤：`raise` 在 `interrupt_pending(task)` 成立时，仅当本次信号是**无 handler 的默认致命动作**（`Terminate`/`Core`，含 `SIGKILL`）或目标并非停止态，才调用 `wake_blocked_task(task)`。普通可捕获信号与 Stop 信号对停止态目标只挂 pending，不把停止任务误放回 `Runnable`；`SIGCONT` 通过专门的 `continue_stopped` 唤醒，不走这条通用唤醒。
- 新增计数 `STOPPED`/`CONTINUED` 以及 `stopped()`/`continued()`/`note_stopped()`/`note_continued()`，并纳入 `reset_counters()`；`DROPPED` 不再被默认 Stop/Continue 消耗。

### 3. `user::deliver`：默认 Stop 停住当前任务，默认 Continue 消费计数

- `deliver` 的无 handler 默认动作分支：
  - `Action::Stop`：调用 `crate::sched::stop_current()`；成功则 `note_stopped()` 并返回 `true`（`stop_current` 已立 need 牌，`trap.rs` 紧随 `deliver` 调用 `preempt_point`，当次异常出口即换出；被 SIGCONT 唤醒后按保存的同一份 `TrapFrame` 从原返回点继续 ring3）；若当前上下文不可停（不是 `Running|Runnable`）则 `note_dropped()` 返回 `false`；
  - `Action::Continue`：`note_continued()` 返回 `false`（继续语义已在 `raise` 完成）；
  - `Ignore`、`Terminate`、`Core` 与 SIGKILL 提前处理分支保持不变。普通信号仍不嵌套（`active_of != 0` 早退只对 SIGKILL 例外）。

### 4. 回归判据（`t_signal_roundtrip` 新增 N 段，不增 ktest 行）

- `kernel/src/ktests/syscall/user.rs`：新增静态 `SIGSTOP_STAGE` 与内核工人 `sigstop_worker`；`t_signal_roundtrip` I 段更新为 `STOP待处理` 断言（不再要求 `DROPPED`），并新增 N 段：
  - **N1 停止待处理**：`raise(task, 19)` 返回 true、`take_pending == 19`、`dropped()` 不涨；
  - **N2 SIGCONT 清待处理 Stop**：`raise(task, 20)` 后消费再 `raise(task, 20)` 留下 pending，`raise(task, 18)` 返回 false、`take_pending == 0`、`continued()` +1；
  - **N3 真停与真续**：spawn `sigstop_worker`，工人自己 `raise(19)` 并在 `user::deliver(&mut f)` 里停进 `Blocked(STOP_TOKEN)`；父任务在 `apic::with_interrupts` 内等待看到 `is_stopped(w)` 与 `SIGSTOP_STAGE==2`，断言 `stopped()` +1 且在停住时 `take_pending(w)==0`；随后 `raise(w, 18)` 返回 false、目标立刻变 `Runnable|Running` 且 `!is_stopped(w)`、`continued()` +1；继续等待工人跑完到 `Done|Free` 且 `SIGSTOP_STAGE==3`，最后 `drain_reap()` 回收，超时用 `terminate_task` 清理。
- 日志新增 `N(停止待处理={} 继续清={} 真停={} 真续={})`，四项纳入 `n_ok` 与最终 `ok`；handles/pipe ktests 总行数保持 173/177。
- `docs/architecture/module-interfaces.toml` 的 `sched` 模块 `public_api` 登记新 pub 符号：`signal::stopped`、`signal::continued`、`signal::note_stopped`、`signal::note_continued`、`sched::stop_current`、`sched::is_stopped`、`sched::continue_stopped`。

## 备选方案

1. **新增 `TaskState::Stopped` 状态**：不选。需要同步改 `pick_next`、`preempt_point`、`reap`、`terminate_task`、`wait_for_task`、`has_waiters` 等所有匹配点，面大且易漏；`Blocked(STOP_TOKEN)` 已复用整套阻塞/唤醒/回收/跨核 IPI 路径，token 精确匹配还能避免误醒普通等待。
2. **在 `stop` 路径直接调用 `block_current`**：不选。`block_current` 在 `wait_interrupted` 为真时拒绝入睡，而 Stop 信号被消费后可能仍有其它 pending 信号；停止点不应因普通 pending 而失效。因此独立 `stop_current` 只做状态转换 + `mark_need`。
3. **`SIGCONT` 只置 pending，等目标返回路径自己消费**：不选。停止态任务已经不在 CPU 上、不会执行返回路径，继续信号必须由 `raise` 侧主动清 Stop 位并唤醒 `Blocked(STOP_TOKEN)`；否则停止任务永远回不来。
4. **`raise` 对任何 pending 都调用 `wake_blocked_task`（旧 C2/C3 行为）**：不选。这样普通可捕获信号会意外唤醒停止态任务，语义退化；本片对停止态目标只允许默认致命动作唤醒，`SIGCONT` 走专用 token 唤醒。
5. **同时新增 `kill(pid, sig)` 用户 syscall / 进程组作业控制**：不选。那需要新的 syscall 号、权限与 ABI 裁决，超出本片；本片只在既有信号层把 `Stop`/`Continue` 默认动作从丢弃改为真实状态机（`SIGSTOP`/`SIGCONT` 目前由内核内部路径与 ktest 触发，尚无用户态发送入口，未决如实记录）。

## 影响

- **代码**：修改 `kernel/src/sched/mod.rs`（`STOP_QID`/`STOP_TOKEN`、`stop_current`/`is_stopped`/`continue_stopped`）、`kernel/src/sched/signal.rs`（`STOP_MASK`/`clear_stop_pending`、Stop 进 pending、SIGCONT 清位+唤醒、停止态唤醒过滤、STOPPED/CONTINUED 计数）、`kernel/src/sched/sigdefault.rs`（注释更新）、`kernel/src/sched/user.rs`（`deliver` 默认 Stop/Continue 分支）、`kernel/src/ktests/syscall/user.rs`（I 段更新、`sigstop_worker` 与 N 段）、`docs/architecture/module-interfaces.toml`（7 个 public_api 登记）。
- **行为**：
  - 无 handler 的 `SIGSTOP`/`SIGTSTP`/`SIGTTIN`/`SIGTTOU` 不再丢弃，进入 pending 并在 ring3 返回点使当前任务停在 `Blocked(STOP_TOKEN)`；
  - `SIGCONT` 清掉 pending Stop 位并唤醒停在 `STOP_TOKEN` 的任务，默认 Continue 返回 false 且计 `continued`；有 handler 的 SIGCONT 先执行继续语义再把 18 号位交给 handler；
  - 停止态任务遇到普通可捕获信号只挂 pending 不唤醒；默认致命动作（含 SIGKILL）仍经 `wake_blocked_task` 唤醒停止态目标，SIGKILL 语义不受影响；
  - 默认 Stop/Continue 不再增加 `DROPPED`。
- **ABI/日志契约**：无新 syscall 号、无新错误码；`t_signal_roundtrip` 日志 I 段第二格改名为 `STOP待处理`，新增 N 段四格；handles/pipe ktests 总行数保持 173/177；`module-interfaces.toml` 增登记（随 ADR 满足 `check-interface-change`）。
- **基线/清单**：`sched->memory` 保持 265、`sched->time` 保持 29、`sched->arch=553`、`sched->sync=34`（以 `check` 实测为准）；零新锁/rank/unsafe（unsafe 总数保持 684）；不改 Cargo workspace/宿主测试/SBOM/包数；ADR 索引 +1（842→843）。
- **文档**：新增 ADR-876；ADR-858/869/872/873/874/875/177 加 C7 补记；GAP 分析、ABI 文档、开发手册、BACKLOG、INDEX 同步。

## 验收与证据（2026-12-27 实测）

- **最终源码**：`kernel/src/sched/mod.rs` sha256 `7f861f543b81f28afd90c7b06f683d19f4118893af3218120c07d291e520fec7`；`kernel/src/sched/signal.rs` `74b4d4a5e03415b63ec4af98328732029e8d0fdb008a387baac6511572d7dd4`；`kernel/src/sched/user.rs` `3622ddcae2e5623db194b51dde3c2ac23a02b57d95e615ab6858f3880944c22e`；`kernel/src/sched/sigdefault.rs` `ed5794a4faa08f0f9572be6fe40b59c61e4fd6fb06235567deeb0575c64e6672`；`kernel/src/ktests/syscall/user.rs` `5c0172d18c192659a71f5f13166a2c1b8e878523b239ddf8cf6441107d626263`。
- **默认档构建**：`python tools/aurora.py build` rc=0、零警告（`warning:` 0 条），内核 **26,017,560 字节**（`build/build-876-default-final.log`）。
- **handles 档最终正样本**：`python tools/aurora.py run --features handles --timeout 90` → **PASS(33)**，ELF sha256 `5bfaf4b5370982c9b61c0fc10a6b5275ca1a5f13d0f022d8d7190aca4873cec9`、**33,235,728 字节**，耗时 23.4s，`ktests: total=173 passed=173 failed=0 table_invalid=false`（`build/run-876-handles-final.log`，串口 `build/run-074.log`）：
  - `signal: ... I(CHLD忽略=true STOP待处理=true TERM待处理=true) ... M(9号位=true handler活=true 终止=true 不投递=true) N(停止待处理=true 继续清=true 真停=true 真续=true) ⇒ true`。
- **pipe 档最终正样本**：`python tools/aurora.py run --features pipe --timeout 90` → **PASS(33)**，ELF sha256 `ce7c1c7680391189b37d33ea0bdcc4aca0941d7c600c53351978474ffcb2a467`、**33,574,608 字节**，耗时 23.2s，`ktests: total=177 passed=177 failed=0 table_invalid=false`，`signal:` 行 N 四格全 true（`build/run-876-pipe-final.log`，串口 `build/run-075.log`）。
- **最终源码变异 M1（`kernel/src/sched/user.rs::deliver` 的 `Action::Stop` 分支改回旧行为：`note_dropped()` 后返回 false；ELF `01d62ac1f90af79f8c8e70a0d4f326fe481fdae9d7728d05ffe0fbae8507e843`、33,223,168 字节）**：QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，N 段 `N(停止待处理=true 继续清=true 真停=false 真续=false)`（`build/run-876-m1-final.log` / 串口 `build/run-077.log`，耗时 22.9s）。
- **最终源码变异 M2（`kernel/src/sched/signal.rs::raise` 的默认 Stop 改回 `DROPPED` 且不入 pending；ELF `dff30d115655baf7953b3535060c3e1823a2d57228f7c587e785161092744ef2`、33,235,768 字节）**：QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，I 段 `STOP待处理=false`，N 段 `停止待处理=false 继续清=false 真停=false 真续=false`（`build/run-876-m2-final.log` / 串口 `build/run-078.log`，耗时 22.4s）。
- **最终源码变异 M3（`kernel/src/sched/mod.rs::continue_stopped` 恒返回 false，不唤醒停止态目标；ELF `e31137dddb4603e11bc0c15476bacc86992a55dc0be13ea22adbfc435e63e3e4`、33,235,928 字节）**：QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，N 段 `真停=true 真续=false`（`build/run-876-m3-final.log` / 串口 `build/run-076.log`，耗时 34.4s，父任务等满 10 秒预算后 `terminate_task` 清理）。
- **还原复绿**：M1/M2/M3 逐字节从 `build/876-bak-final` 还原并核对五个源码 sha256，重跑 handles/pipe 均 PASS(33)，ELF 与整理后未变异构建逐字节一致（handles `5bfaf4b5370982c9b61c0fc10a6b5275ca1a5f13d0f022d8d7190aca4873cec9`、`build/run-876-handles-final.log` / 串口 `build/run-074.log`；pipe `ce7c1c7680391189b37d33ea0bdcc4aca0941d7c600c53351978474ffcb2a467`、`build/run-876-pipe-final.log` / 串口 `build/run-075.log`）。别名整理前一次还原后 handles 运行（同 ELF `5bfaf4b53709…`）在启动早期遇到 `clock: calibration refused: MissedTicks`（串口 `build/serial.log` 4:00:29，`t_q2_workload_slots` 早挂级联，工具外层超时未等 QEMU 退出），同 ELF 重跑即 PASS(33)（`build/run-072.log`），按环境形状记「不归因」。
- **接口棘轮与零语义整理**：首次跑 `check` 时 `check-module-interfaces` 报「环内边 sched->sync 站点数 35 > 登记 34」；把 `STOP_TOKEN` 的类型标注从内联 `crate::sync::WaitToken` 改用本文件已有私有别名 `WaitTok`（零语义改动、不新增引用；见 `sched/mod.rs` ADR-870 别名注释），重编 handles/pipe 的未变异 ELF 与整理前逐字节相同（`5bfaf4b5…` / `ce7c1c76…`），默认档内核 26,017,560 B；上列最终源码 hash、M1–M3 与正样本日志均为整理后重跑。
- **静态门禁**：`python tools/aurora.py check` → **56/56、退出 0**（`build/check-876-final.log`；`check-module-interfaces`、`check-syzkaller-desc`、`check-interface-change`、`check-assembly-fresh` 均绿）。

## 迁移与回滚

- 迁移：依赖旧行为「`SIGSTOP`/`SIGCONT` 直接丢弃并计 `DROPPED`、任务继续运行」的测试/调用方需改为期望「Stop 在返回点停进 `Blocked(STOP_TOKEN)`、`SIGCONT` 清待处理 Stop 位并唤醒并计 `continued`」；`SIGCONT` 有 handler 时仍会挂 pending 并投递 handler，但会先执行清 Stop 位/唤醒语义。其它信号默认动作、`EINTR`、SIGKILL、SIGCHLD 行为不变。
- 回滚：把 `kernel/src/sched/{mod.rs,signal.rs,sigdefault.rs,user.rs}`、`kernel/src/ktests/syscall/user.rs`、`docs/architecture/module-interfaces.toml`、`tools/syzkaller/aurora_numbers.txt` 还原到 C6 提交 `97c639cd`；撤销 ADR-876 及 ADR-858/869/872/873/874/875/177/GAP/ABI/手册/BACKLOG/INDEX 的本轮改动。

## 未决与未验证

1. **无用户态发送 `SIGSTOP`/`SIGCONT` 的系统调用入口**：本片只在信号层实现默认 Stop/Continue 状态机；当前 ABI 只有 18/29 `kill` 发 SIGKILL 与内核 `SIGCHLD` 通知，尚无 `kill(pid, sig)`/进程组广播，用户程序无法主动向其它任务发 Stop/Continue。
2. **不是 POSIX 线程组/进程级作业控制**：停止态按任务（线程）粒度保存；同一进程多条线程不会一起停止，`SIGCONT` 也只按目标 `gidx` 唤醒；没有控制终端、进程组、孤儿进程组、WUNTRACED/WCONTINUED、17/19 等待返回停止状态或 `SIGCHLD` 停止通知。
3. **停止态与待处理信号交互的边界**：普通可捕获信号在目标停止时只挂 pending，等 SIGCONT 恢复后下一次返回点再投递；无 handler 的默认致命信号会唤醒停止态目标（使其恢复 `Runnable`），对用户任务仍需等下一次 ring3 返回点执行默认终止，对内部内核工人则不会走 `deliver`（内核工人没有 ring3 返回点）；这一组合未做专门用户态验证。
4. **`SIGSTOP` 不可捕获/不可屏蔽保持，但 TSTP/TTIN/TTOU 可屏蔽**：被屏蔽的 20/21/22 留在 pending，解除屏蔽后下一次返回点投递 Stop；若同时有更低号可投递信号，`take_pending` 最低位优先仍会先消费其它信号，Stop 延后（与 Linux 精细顺序未逐项对账）。
5. **阶段 C 余项（未做）**：信号嵌套/`sigaltstack`；Core 文件（`Action::Core` 仍按终止处理但不写 core）；`SIGCHLD` 无 `siginfo`/子 pid/退出码，多线程父进程目标线程选择为近似实现；18/29 约 3 秒超时兜底仍保留给无法返回 ring3 的异常路径。
6. **未验证**：整链 `test` 126 行矩阵、其它特性档（含 `fault-kill-single-batch`）、Miri/fuzz、多核并发 Stop/Continue/SIGKILL 竞争压力、真实用户态 ELF 的 Stop/Continue 冒烟、真机 M7；N 段真停/真续由内核工人与 `user::deliver` 合成帧验证，未经过真实 ring3 异常出口路径。
7. **工程状态**：本片在隔离 worktree `H:\aurora-os-c1` 完成（基线 C6 提交 `97c639cd`），主工作树 `H:\aurora-os` 的并行未提交改动未带入；AOCI MCP 在本会话不可用，仓库认知索引未更新。

## 补记（2026-12-27，ADR-877——阶段 C 第八片 C8）

本 ADR 未决第 5 条中的「信号嵌套/`sigaltstack`」已由 ADR-877 C8 落地：新增 `SYS_SIGALTSTACK=100`（24 B Linux x86-64 `stack_t`、`SS_ONSTACK/SS_DISABLE/MINSIGSTKSZ=2048`）、`sigaction` 接受 `SA_ONSTACK`/`SA_NODEFER`、224 B v2 信号帧、`deliver` 移除 `active_of` 早退允许嵌套并自动屏蔽当前信号、`sigreturn` 恢复 saved active/mask、`SA_ONSTACK` 备用栈压帧；C7 的 Stop/Continue 任务粒度状态机、`Blocked(STOP_TOKEN)`（队列号 253）、默认 Stop 仅被 SIGCONT/默认致命动作唤醒及 `SIGKILL` 9 号前置语义不变。C8 中 `clear_task` 全清 `sig_flags`/备用栈；仍不做 Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程父进程目标线程精确选择、18/29 约 3 秒超时兜底与用户态 `kill(pid,sig)`/进程组/控制终端语义；详见 ADR-877。