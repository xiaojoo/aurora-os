# ADR-878：阶段 C 第九片——SIGCHLD 的 siginfo/子 pid/退出码、父线程精确选择与去 kill 超时兜底

状态：提议（草案，2026-12-27；阶段 C 第九片 C9 已实施并实测；阶段 C 余项 Core 文件与完整信号 ABI/用户态入口未做）

关联：ADR-858（阶段 C 路线）、ADR-869（默认动作与 Core 仅分类）、ADR-870（18/29 kill 走信号与阻塞唤醒）、ADR-873（SIGCHLD 通知与父线程近似选择）、ADR-874（handler-active SIGKILL）、ADR-875/876/877（C6–C8）、ADR-044（环内边站点棘轮）、`docs/design/user-abi-capability.md`、`docs/GAP-ANALYSIS-2026-12-26.md`、`BACKLOG.md`

---

## 背景

C8（ADR-877）之后，阶段 C 仍余三项与信号/进程收工直接相关的缺口，实测代码现状是：

1. **`SIGCHLD` 没有子进程信息**：`notify_child_exit` 只接收 `Option<(u16, u32)>`（父 pid/世代），在父进程名下任选一条有 handler 的活跃线程 `raise(17)`，不带子 pid、退出原因或退出码；`signal` 表没有 `siginfo` 存储，用户态也无从得到 `si_pid/si_code/si_status`。
2. **多线程父进程目标线程是近似的**：旧逻辑按全局任务号扫描，遇到第一条「同父 pid 且有 `SIGCHLD` handler」就投递；既不看该线程是否屏蔽了 17 号位，也不看是否阻塞等待，更不排除停在作业控制停止态 `Blocked(STOP_TOKEN)` 的线程。若第一条有 handler 的线程恰好屏蔽了 17，信号会挂在它身上，真正未屏蔽且正在等待的线程收不到通知。
3. **18/29 仍带约 3 秒超时强制兜底**：`kill_process_threads` 对用户任务 `raise(9)` 后在 `yield_now` 循环里以 `hz()*3` 周期为预算等待；超时后按快照的等待 token 摘等待队列/取消定时器，并对仍然存活的用户线程调用 `terminate_task_if` 强行收槽。这把「SIGKILL 经 ring3 返回点投递」降级成了墙钟猜测，超时值还会随 `hz`/时钟环境漂移。

本片裁决上述三项的 ABI、存储、选择与等待语义，并在同一片内实施、补 ktest、做变异证红；不改既有系统调用号、不扩 `siginfo_t` 到用户栈投递（留给 C11 完整信号 ABI）、不实现 Core 文件（留给 C10）。

## 决策

### 1. `siginfo_t`：128 字节 Linux x86-64 值的打包存储（每任务一个 `AtomicU64`）

- 在 `kernel/src/sched/signal.rs` 新增 Linux x86-64 常量：`SI_USER=0`、`SI_KERNEL=0x80`、`CLD_EXITED=1`、`CLD_KILLED=2`、`CLD_DUMPED=3`、`SIGINFO_BYTES=128`。
- 新增 `pub struct SigInfo { raw: [u32; 32] }`（128 字节值表示，不实现 `repr(C)` 外部布局），字段按 Linux x86-64 偏移：`si_signo@0`、`si_errno@4`、`si_code@8`、SIGCHLD 的 `si_pid@16`、`si_uid@20`、`si_status@24`。`to_bytes()` 按小端输出 128 字节，为 C11 写用户栈准备。
- 构造规则：
  - `SigInfo::for_signal(signo, code)`：通用记录，写 `si_signo` 与 `si_code`（当前投递缺失记录时生成 `SI_KERNEL`）。
  - `SigInfo::for_child(child_pid, exit_code)`：`signo=17`；若 `exit_code ∈ 128..=128+NSIG`（Aurora 的「被信号杀死」编码 `128+signo`）记 `code=CLD_KILLED, status=exit_code-128`；否则记 `code=CLD_EXITED, status=exit_code & 0xFF`，`pid=child_pid`。`CLD_DUMPED` 常量先定义但本片不产生（Core 文件未实现，见 C10）。
- 存储：信号表布局扩为 6 段，在 `handlers` 之后追加每任务一个 `AtomicU64` 的 `siginfo` 区。打包布局为 `signo[0..8] | code[8..24] | pid[24..40] | status[40..56]`（56 bit），全 0 表示「无记录」。`cap=2048` 时总表从 851,968 B / 208 页增至 **868,352 B / 212 页**；`table_bytes(cap)` 仍由同一函数计算，不新增 `MAX_*`。
- 新增 public API：`stash_siginfo(task, &SigInfo)`、`stash_child_exit(task, child_pid, exit_code)`、`stored_siginfo(task)`、`take_siginfo(task, signo)`、`pending_of(task)`；`clear_task` 一并清空该任务的 `siginfo` 槽，槽复用不得继承死者的子进程记录。
- **合并策略**：标准信号 `SIGCHLD` 本来合并为一位 pending；本片每个任务只保留**最近一次**子进程退出记录（后写覆盖），不做排队，也不承诺多次子进程退出的逐条 `siginfo` 队列。这与当前 u32 待处理位图和「默认忽略只计一次」的既有语义一致；需要完整排队时应由后续 `SIGCHLD` 队列/`waitid` 切片裁决。

### 2. 父进程目标线程精确选择

`notify_child_exit(parent: Option<ChildExit>)` 保持 ADR-873 的世代校验（父 `pid` 存活且 `parent_gen == 当前世代` 才通知），在父进程名下仍活跃的线程中按以下评分表选一个目标：

| 分数 | 条件 |
| --- | --- |
| 0 | 有 `SIGCHLD` handler、17 号未被屏蔽、当前处于**阻塞等待**（`Blocked(t)` 且 `t != STOP_TOKEN`） |
| 1 | 有 handler、17 号未被屏蔽、Running/Runnable |
| 2 | 有 handler，但 17 号被屏蔽 |
| 3 | 无 handler、17 号未被屏蔽 |
| 4 | 无 handler 且 17 号被屏蔽 |

- 同分取全局任务号 `gi` 最小者。
- 排除 `Blocked(STOP_TOKEN)` 的作业控制停止线程（不把通知投给暂停中的线程）；`Free`/`Done` 等非活跃槽自然跳过。
- 选中后先 `stash_child_exit(gi, child_pid, exit_code)`，再 `signal::raise(gi, 17)`。`raise` 对「有 handler 且未屏蔽」会走既有 `wake_blocked_task` 唤醒阻塞等待者；无 handler 仍按默认 `Ignore` 只计一次 `IGNORED`（`sigdefault` 语义不变），不创建 pending。
- 选择逻辑在放掉 RUNQ/VMM 等锁之后执行；读取任务状态/信号表沿用既有原子接口，不新增锁、不新增 rank，不改变 `proc_thread_exited` 的无锁口径。

### 3. 删除 18/29 的约 3 秒墙钟超时与强制收槽兜底

- `kill_process_threads` 对 `is_user(gi)` 的线程：`signal::raise(gi, 9)` 后只记录 `(gi, id)` 快照；随后在调度器驱动的循环里 `yield_now()` 直到 `task_gone(gi, id)`（任务槽换住户或变 `Free`）。**没有墙钟预算，不按快照 token 摘等待链/取消定时器，不对仍存活的用户线程调用 `terminate_task_if`。**
- `is_user(gi)` 为假的内核线程（没有 ring3 返回点、测试夹具）保留带 `Task::id` 校验的同步 `terminate_task_if`；这是唯一保留的同步收槽分支。
- 安全论证：用户线程的 SIGKILL 由下一次 ring3 返回点进入 `user::deliver`，在 `take_kill_pending` 分支直接 `park_fields(exit_code(9))` 终止（ADR-870/874）。`kill_process_threads` 自己通过 `yield_now` 让出 CPU，目标得以上调度并返回 ring3；`raise(9)` 对阻塞任务是致命未屏蔽信号，会经 `wake_blocked_task` 唤醒它。等待期间若槽被回收复用，`id` 校验保证不触碰新住户。
- 残余风险（显式记录）：如果内核不变量被破坏，某用户线程永远回不到 ring3 返回点，18/29 将保持等待而不是凭墙钟强杀。这是本片有意接受的取舍：与其在超时后对可能仍持有内核资源/映射的用户任务强行回收，不如暴露不变量故障；该风险未在真实故障注入下验证。

### 4. 门禁与计数

- `docs/architecture/module-interfaces.toml`：`sched` 模块 `public_api` 登记 `signal::SI_USER/SI_KERNEL/CLD_EXITED/CLD_KILLED/CLD_DUMPED/SIGINFO_BYTES/SigInfo/stash_siginfo/stash_child_exit/stored_siginfo/take_siginfo/pending_of` 与 `proc::ChildExit`；因删除等待队列摘链/定时器取消与墙钟预算，环内边棘轮 `sched->sync` 34→**32**、`sched->time` 29→**28**（实测收紧，不保留余量）。
- 不新增系统调用号、不新增 `unsafe`、不新增锁/rank、不新增 `MAX_*`；`sched->memory`/`sched->arch` 不增长。

## 回归判据与 ktest（`t_signal_roundtrip` 新增 P 段，不新增 ktest 行）

- **P1 纯值布局**：`SigInfo::for_child(7, 137)` 必须满足 `signo=17`、`code=CLD_KILLED`、`child_pid=7`、`child_status=9`；`to_bytes()` 在偏移 0/8/16/24 分别读出 17/2/7/9（小端），证明 Linux x86-64 `siginfo_t` 偏移正确。
- **P2 精确选择与真实退出码**：父进程 `ppid` 下挂三条同 proc 的内核测试线程：`w_masked`（有 handler、屏蔽 bit17）、`w_wait`（有 handler、未屏蔽、阻塞在 14 号等待队列）、`w_run`（有 handler、未屏蔽、自旋），按 `w_masked < w_wait < w_run` 分配槽号；子进程以 `kill_current_code(42)` 自然收工触发真实 `proc_thread_exited(42)` → `notify_child_exit`。断言：只有 `w_wait` 的 `pending_of & bit17 != 0`，`w_masked`/`w_run` 未收到；`stored_siginfo(w_wait)` 为 `signo=17, code=CLD_EXITED(1), child_pid=子 pid, child_status=42`，字节偏移 16/24 同样吻合。
- **清理判据**：父任务恢复原 `proc_id` 后 `ppid` 丢弃成功；测试线程退出前摘掉父 pid，避免把未 `proc_attach_thread` 的测试线程计入父进程线程数。
- **变异证红**：把评分表改成「有 handler 即 0 分、忽略屏蔽/等待状态」（模拟旧的近似选择），handles 档必须 `FAIL(35)`、`ktests 172/173`，P 段仅「SIGCHLD记录/精确选中=false」。

## 备选方案

1. **每任务保存完整 128 字节 `siginfo` 数组（`cap × 128 B = 256 KiB`）**：不选。当前只产生 `SIGCHLD` 一条记录，完整数组会推高启动期连续页分配并新增容量面；56 bit 打包值足以保留 `signo/code/pid/status`，C11 再按需扩成完整值。
2. **按子进程队列保存多条 `SIGCHLD` siginfo**：不选。现有标准信号位图只有一位 pending，且 L2 已锁定「多线程子进程只通知一次」；排队需要新容量/新 API 与 `waitid` 语义，超出本片范围，已明确列为只保留最近一条。
3. **保留 3 秒兜底但把预算改为固定 TSC 周期**：不选。用户明确要求去掉超时兜底；墙钟兜底无法证明目标「已死」，还可能强杀仍持锁/持映射的活任务，掩盖返回路径不变量故障。
4. **父线程选择只看「有 handler 且未屏蔽」不看阻塞等待**：不选。唤醒阻塞等待者可以让 `waitpid`/等待循环立即返回；若选一个自旋未阻塞线程，正在阻塞等待父线程会错过即时唤醒。评分表同时区分屏蔽与等待两种维度，变异证红也覆盖两者。
5. **选择时把 `SIGCHLD` 投给所有未屏蔽有 handler 的线程**：不选。标准信号是单 bit pending，投给多线程会造成重复处理/多次唤醒；保持单目标并记录选择规则更可验证。

## 影响

- **代码**：`kernel/src/sched/signal.rs`（`SigInfo`/常量/打包/存取/`layout_offsets` 6 元组/`clear_task` 清 siginfo）、`kernel/src/sched/proc.rs`（`ChildExit`，`proc_thread_exited`/`proc_terminate_empty`/`proc_finish_empty` 返回父通知）、`kernel/src/sched/mod.rs`（`notify_child_exit` 评分选择与 `stash_child_exit`；`kill_process_threads` 去超时兜底与死分支）、`kernel/src/sched/user.rs`（更新 ADR-874 注释）、`kernel/src/ktests/syscall/user.rs`（P 段与三个测试工人）。
- **ABI/日志**：不新增 syscall；`signal: 动态表 槽=2048 字节=868352 页=212`（原 851968/208）；`siginfo_t` 仅在内核存储，尚未写入用户栈（C11）。
- **门禁**：`check-module-interfaces` 登记新符号并收紧棘轮；`check-interface-change` 依赖本 ADR；`check-doc-numbers`/`check-syzkaller-desc` 按实测刷新；ADR 索引 +1。
- **阶段 C 余项**：Core 文件真正生成（C10，待做）；完整 `siginfo_t`/`ucontext_t`/`SA_RESTORER`/`SA_SIGINFO`、`SIG_BLOCK`/`SIG_UNBLOCK`、用户态信号入口（C11，待做）。

## 验收与证据（2026-12-27 实测）

- **最终源码**：`kernel/src/sched/signal.rs` sha256 `174f9b8ee909823841b82bb669e04f6619d527dffc7221fe941530f493236ffe`；`kernel/src/sched/proc.rs` `d67834da32de1aede799106c9cf70c1945cc2f0d8399f49bd9d9b29dc7e1a86c`；`kernel/src/sched/mod.rs` `2a532ac9c139488b8972b6711c0c1a3df75f029c55b68833d721f84c77c0f67e`；`kernel/src/sched/user.rs` `dd7e6cb154fb2fb88b8f4e5f0915ac7db698f8a60b08bb6832d65cf271328957`；`kernel/src/ktests/syscall/user.rs` `0a2b8e4e59857d340a978c8e08c2bea3c6df68b477e70ce15af138c01fe612c2`。
- **默认档构建**：`python tools/aurora.py build` rc=0、零警告，内核 **26,084,968 字节**（`build/build-878-default-final.log`）。
- **handles 档最终正样本**：`python tools/aurora.py run --features handles --timeout 90` → **PASS(33)**，ELF sha256 `0caf2a39d6a0a3c91a6a546aa39e9d97217daeedfc228610e3e4e82ef29ea056`、**33,357,248 字节**，耗时 22.0s，`ktests: total=173 passed=173 failed=0 table_invalid=false`（`build/run-878-handles-final.log`，串口 `build/run-097.log`）：`signal: 动态表 槽=2048 字节=868352 页=212 ... P(布局=true SIGCHLD记录/精确选中=true 清理=true) ⇒ true`。
- **pipe 档最终正样本**：`python tools/aurora.py run --features pipe --timeout 90` → **PASS(33)**，ELF sha256 `1ee5890ae664fc71a29d21821c724725926f006af501cb584d692ab8e3a4eee6`、**33,691,856 字节**，耗时 23.3s，`ktests: total=177 passed=177 failed=0 table_invalid=false`，P 段三格全 true（`build/run-878-pipe-final.log`，串口 `build/run-098.log`）。
- **变异证红（评分表退化为「有 handler 即 0 分」，忽略屏蔽/等待）**：ELF sha256 `69df7dee4d7a2ff13dad96554c8f84c923317d4306e91472c0de8ab511affe1d`、33,348,592 字节、耗时 22.5s，**FAIL(35)**、`ktests: total=173 passed=172 failed=1`，P 段 `P(布局=true SIGCHLD记录/精确选中=false 清理=true)`，`t_signal_roundtrip -> failed`（`build/run-878-mut-select.log`，串口 `build/run-096.log`）。随后按原评分表逐字节还原。
- **静态门禁**：`python tools/aurora.py check` 退出 0，`[ ok ]` 计数 **56**（`build/check-878-fourth.log`；中间失败记录 `build/check-878-first/second/third.log` 分别为 module-interfaces 未登记新 API、interface-change 缺同轮 ADR、syzkaller 表头哈希过期，均已处理）。
- **未保留超时符号**：`sched/mod.rs` 中已无 `kill_wait_budget`/`pend_has`/`pend_q`/`pend_seq`；用户线程分支只保留 `raise(9)` 与无期限 `yield_now` 等待，内核线程分支保留 `terminate_task_if`。

## 未决与未验证

1. **Core 文件未做**：`Action::Core` 仍与 `Terminate` 合并终止，不写 core；`CLD_DUMPED` 暂不产生，留给 C10。
2. **完整信号 ABI 未做**：`siginfo_t` 仅内核打包存储，尚未构造用户栈 128 字节 `siginfo_t`/`ucontext_t`，无 `SA_SIGINFO` 三参数 handler、`SA_RESTORER`、trampoline；`sigaction` 仍无 `oldact` 结构；`SIG_BLOCK`/`SIG_UNBLOCK` 与用户态入口留给 C11。
3. **`SIGCHLD` 只保留最近一条**：多次子进程退出会覆盖成最后一次，标准信号合并语义；不提供逐条 `waitid` 队列，未验证多子进程并发退出的丢失/覆盖行为。
4. **无超时等待的风险未做故障注入**：如果内核不变量破坏导致用户线程永不返回 ring3，18/29 会无限等待；真实掉盘/坏帧/内核栈损坏等场景未验证。
5. **测试形态**：P 段使用内核测试线程与合成 `TrapFrame` 检验选择与存储，未经过真实 ring3 子进程/真实 ELF 信号 handler；`w_wait` 通过 14 号测试等待队列阻塞，真实用户 `waitpid` 路径与多核并发通知未验证。
6. **工程状态**：本片在隔离 worktree `H:\aurora-os-c1` 实施；AOCI MCP 在本会话不可用，仓库认知索引未更新。