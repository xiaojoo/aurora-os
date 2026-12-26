# ADR-872：阶段 C 第三片——EINTR 与普通信号唤醒阻塞等待

状态：提议（草案，2026-12-27；阶段 C 第三片 C3 已实施并实测，阶段 C 余项未做）

关联：ADR-858（阶段 C 路线：信号屏蔽、kill 走信号、`EINTR`、`SIGCHLD`/wait）、ADR-869（C1：默认动作表、不可捕获语义、槽状态清理）、ADR-870（C2：18/29 kill 走 SIGKILL 与阻塞唤醒）、ADR-177（信号族 67/68/69）、ADR-053（`sync` 不反向依赖 `sched` 的 WaitOps 反转表）、ADR-058（带时限等待 P6b）、ADR-044（模块接口站点棘轮）、ADR-179（栈数组不许跟容量走）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/design/user-abi-capability.md`、`docs/Aurora OS 开发手册（企业级）V1.2.md`、`docs/architecture/module-interfaces.toml`、`BACKLOG.md`

---

## 背景

ADR-870（C2）只把 `SIGKILL` 接到了阻塞唤醒上：`block_current` 看到 9 号 pending 就拒绝再次入睡，普通信号（如 `SIGTERM`、`SIGUSR1`）仍留在 pending，直到任务下一次因为别的原因回到 ring3 返回点才投递。阻塞在 event wait、pipe 读写或进程等待上的任务因此：

1. 普通信号不会让阻塞 syscall 提前返回，Linux 的「阻塞调用被信号打断返回 `EINTR`」语义没有；
2. 任务即使挂着默认终止信号，也会一直睡到超时或外部事件，默认动作迟迟不执行；
3. `sync::WaitQueue` 与 `sched` 之间隔着 `WaitOps` 反转表（ADR-053：`sync` 不依赖 `sched`），等待层没有任何「是否被信号打断」的查询口径；
4. Aurora ABI 的 `-4` 已被 `AbiError::Denied` 占用，不能为了对齐 Linux 的 `-EINTR` 复写旧码号，只能追加新错误码。

本片做「未屏蔽的待处理信号唤醒阻塞任务、可中断等待返回 `EINTR`（Aurora ABI 码 -19）、阻塞门与等待判据同口径」；`SIGCHLD`/wait、真实作业控制、信号嵌套/`sigaltstack`、Core 文件、handler-active 时 `SIGKILL` 的边界仍不在本片。

## 决策

### 1. 可投递 pending 判据：`signal::interrupt_pending(task)`

- 新增 `pub fn interrupt_pending(task: usize) -> bool`：`pending` 与 `mask` 都取 `Acquire` 读；`blocked = mask & !UNBLOCKABLE`；`(pending & !blocked) != 0`。只读不消费，与 `take_pending` 同一过滤口径（`SIGKILL`/`SIGSTOP` 两位不受屏蔽字影响）。
- `signal::raise` 在 `pending.fetch_or(bit)` 之后改用 `if interrupt_pending(task) { wake_blocked_task(task); }`：任意未屏蔽的待处理信号都立即唤醒阻塞目标；被屏蔽的信号仍留在 pending，不打断阻塞。ADR-870 的 SIGKILL 也走这条一般路径。
- 保留 C2 的 `pub fn kill_pending(task) -> bool`（只读 9 号位，public_api 仍登记，避免额外接口删改）；`block_current` 与等待层统一改用更一般的 `interrupt_pending`。

### 2. 等待层扩展：`WaitError::Interrupted` / `WaitOutcome::Interrupted` / `WaitOps::interrupted`

- `sync::WaitError` 追加 `Interrupted`；`sync::WaitOutcome` 追加 `Interrupted`。
- `sync::WaitOps` 追加字段 `interrupted: fn(usize) -> bool`；`DEFAULT_WAIT_OPS` 用 `no_interrupted`（恒 false），由 `sched::install_wait_ops` 填 `wait_interrupted`。
- `WaitQueue::wait_while`：
  - 入队前条件已成立 ⇒ `Ok(true)`（条件优先）；
  - `(o.block)(me, tok)` 返回 false 时，若 `(o.interrupted)(me)` 为真 ⇒ `Err(WaitError::Interrupted)`，否则仍为 `Err(WaitError::NotInstalled)`；
  - 醒来摘链后先判 `cond()` ⇒ `Ok(true)`；条件假且 `interrupted()` 真 ⇒ `Err(Interrupted)`；否则 `Ok(false)`。
- `WaitQueue::wait_while_until` 同理：`block` 失败且被中断 ⇒ `Ok(WaitOutcome::Interrupted)`；醒来摘链并 `timer_del` 后按固定优先级分结局：`Condition > Interrupted > TimedOut`（条件成立时不能因为同时挂着信号就把已经就绪的数据丢掉）。
- 被中断路径同样摘除 wait queue 节点与 timer 项，不留下轮项/队列残留。

### 3. 调度器接线与 `block_current` 同口径门

- `sched/mod.rs` 新增私有 `fn wait_interrupted(task: usize) -> bool { crate::sched::signal::interrupt_pending(task) }`，同时供 `install_wait_ops` 的 `interrupted` 字段与 `block_current` 使用。
- `block_current` 开头的拒绝入睡判据从 `signal::kill_pending(me)` 改为 `wait_interrupted(me)`：任意可投递待处理信号都阻止再次入睡。这样「信号在入队前到」「信号在阻塞后被 raise 唤醒」「醒来后、再次入睡前到」三条时间线都不会丢信号；`wait_while`/`wait_while_until` 由 `interrupted` 判成 `Interrupted`，`sleep_until` 返回 false，调用方按自己的返回契约处理。

### 4. ABI 错误码与阻塞 syscall 映射

- `AbiError` 末尾追加 `Interrupted = 19`；`pub const E_INTR: u64 = err_ret(AbiError::Interrupted)`，数值为 `u64::MAX - 18`（即 -19）。不复用已占用的 `-4`（`Denied`）。
- `sys_event_wait`：`Ok(WaitOutcome::Interrupted)` 与 `Err(WaitError::Interrupted)` 都返回 `E_INTR`；`Condition`、`TimedOut`、`NoCapacity` 原行为不变。
- pipe 阻塞读写（`fd_io`）：`WaitError::Interrupted => E_INTR`，其它错误仍 `E_EXHAUSTED`；非阻塞路径不变。
- `wait_on_proc`（17/19 号）：
  - `signals == 0` 的 `sleep_until` 支路醒来后若 `wait_interrupted_now()` 为真 ⇒ `E_INTR`，否则仍回 0；
  - `wait_for_proc` 返回 `Some(code)` 时终止结果优先；返回 `None` 且 `wait_interrupted_now()` 为真 ⇒ `E_INTR`，否则仍回 0（超时）。
- `wait_interrupted_now()` 是 `#[cfg(feature = "handles")]` 的本地薄函数，只调 `signal::interrupt_pending(sched::current_id())`，不消费 pending（消费仍由返回路径 `take_pending` 完成）。

### 5. 门禁登记与棘轮

- `docs/architecture/module-interfaces.toml` 注册 `signal::interrupt_pending` 一条 public_api。
- `sched/user.rs` 顶层引入 `use crate::sync::{WaitError, WaitOutcome};`，把 event wait / pipe 等待分支的 7 处全路径改裸名；`sched->sync` 环内站点实测从 36 降到 34，登记同步收紧为 34（ADR-044 不允许为功能抬基线，下降也要收紧）。
- `tools/syzkaller/aurora_numbers.txt` 由 `tools/gen_syzkaller_numbers.py` 重新生成：只更新 `kernel/src/sched/user.rs` 的 sha256 头，条目仍 96 条（未新增 syscall 号）。
- 零新锁/锁序 rank、零新 `unsafe`。

### 6. 测试扩展

- `kernel/src/ktests/syscall/user.rs` 的 `t_signal_roundtrip` 新增 K 段：
  - K0：屏蔽 11 号后 `raise(11)`，`interrupt_pending=false` 且 `take_pending=0`；清屏蔽后 `interrupt_pending=true`、`take_pending=11`；
  - K1：启动上下文真实阻塞在 `SYS_EVENT_WAIT`（`timeout_ms=u64::MAX` 让 deadline 落 `u64::MAX`，等待必须由唤醒驱动），新 worker `sig_eintr_waker` 等目标 `Blocked` 后 `raise(11)`；断言 `rax == E_INTR`、`E_INTR == u64::MAX - 18`、pending 11 被取走、timer 残留不变、worker 被回收；waker 在 raise 未唤醒时兜底 `wait_queue(10).wake_all()`，保证变异时用例收敛而不是挂死；
  - K2：17/19 号 `SYS_OBJECT_WAIT` 的两条支路（`signals=WAIT_TERMINATED` 走 `wait_for_proc`、`signals=0` 走 `sleep_until`）在预先挂起可投递信号时立即回 `E_INTR` 并取走 11 号，随后清理 proc/job/handle。
- `kernel/src/ktests/sched/sched.rs` 的 `t_wait_timeout` 新增场景 3/4 与 `p6b_signal_waker`：
  - 场景 3：`wait_while` 被 `SIGTERM` 打断回 `Err(WaitError::Interrupted)` 且 `take_pending==15`；waker 未唤醒时兜底 `wake_all` 防挂死；
  - 场景 4：`sleep_until(now + window_cycles(20))` 被信号提前唤醒返回 false、耗时 `< window_cycles(3)`、`take_pending==15`。
- `kernel/src/ktests/syscall/pipe.rs` 对 `WaitOutcome`/`WaitError` 的匹配补 `Interrupted` 两臂（保持穷尽匹配编译期证人）。

## 备选方案

1. **改变 `WaitOps::block` 签名让它返回中断错误**：不选。`block` 已被定时器等待、进程等待等共用；改签名会波及全部调用方，且 `sync` 与 `sched` 的依赖反转边界会被错误码语义污染。保留 bool 返回，由等待层在失败/醒来后调用 `interrupted` 判别，`block_current` 与等待层共用同一判据。
2. **把 EINTR 复用 Linux 的 -4**：不选。Aurora ABI 的 `-4` 早已是 `Denied`，复用会静默改变既有调用方对 `-4` 的解释；错误码只能末尾追加。
3. **`wait_while_until` 先判中断再判条件**：不选。条件是业务侧的已就绪事实（例如事件计数/pipe 可读），如果与信号同时发生，先返回数据更接近 Linux「可完成则不返回 EINTR」的语义；因此固定优先级 `Condition > Interrupted > TimedOut`。
4. **只对装了 handler 的信号打断等待**：不选。默认终止/核心转储信号没有 handler 也必须先把任务从阻塞里唤醒，才能回到返回点执行默认动作；`raise` 已对默认 Ignore/Stop/Continue 做了过滤，进入 pending 的只剩余需要投递或终止的信号。
5. **在 `block_current` 里检查所有 pending 而不区分屏蔽字**：不选。被屏蔽信号必须留在 pending 但不打断等待；`interrupt_pending` 用 `mask & !UNBLOCKABLE` 与 `take_pending` 同口径过滤。
6. **顺手修 `sys_event_wait` 的超时单位不匹配**：不选。它是本片发现的既有缺陷（`now_us()` 微秒 deadline 交给按 TSC cycles 比较的 wheel），修改会改变 76 号 syscall 的超时行为，超出本片范围；本片用 `u64::MAX` 路径验证中断并把它记入未决。

## 影响

- **代码**：修改 `kernel/src/sync/mod.rs`（WaitError/WaitOutcome 扩展、WaitOps 新字段、两个等待函数的中断判定）、`kernel/src/sched/signal.rs`（`interrupt_pending`、`raise` 唤醒改造）、`kernel/src/sched/mod.rs`（`wait_interrupted`、`install_wait_ops`、`block_current`）、`kernel/src/sched/user.rs`（`AbiError::Interrupted=19`/`E_INTR`、event/pipe/wait 映射、`wait_interrupted_now`）、三处 ktest、`docs/architecture/module-interfaces.toml`、`tools/syzkaller/aurora_numbers.txt`。
- **行为**：
  - 未屏蔽的待处理普通信号会立刻唤醒阻塞等待；event wait/pipe 阻塞读写/进程等待返回 `-19`；被屏蔽信号仍留在 pending 不打断等待；
  - 条件已成立时优先返回条件成功，不因同时有信号而返回 EINTR；
  - `SIGKILL` 语义保持（`UNBLOCKABLE` 使 `interrupt_pending` 恒为真），C2 的默认终止/退出码 137 不变；
  - 内核内部等待调用方（如 `notify_broker`）仍忽略等待结果，不新增用户可见 ABI。
- **ABI/日志契约**：新增错误码 `-19`（`E_INTR = u64::MAX - 18`）；无新 syscall 号；`t_signal_roundtrip` 日志新增 K 段四格，`t_wait_timeout` 日志新增场景 3/4 与 took/elapsed；ktests 条数不变（handles 173、pipe 177）。
- **基线/清单**：`sched->sync` 站点 36→34；`signal::interrupt_pending` 新增 public_api；syzkaller 号表文件哈希更新；预期 `docs/BASELINE.md`/SBOM/包数不变，ADR 索引 +1。
- **文档**：新增 ADR-872；ADR-858/869/870/177 加补记；GAP 分析、ABI 文档、开发手册、BACKLOG、INDEX 同步。
- **风险**：`sys_event_wait` 有限超时可能因既有微秒/周期单位不一致而过早到期（未修、未由本片验证）；handler-active 时 `SIGKILL` 边界仍按 ADR-870 未决。

## 验收与证据（2026-12-27 实测）

- **最终源码**：`kernel/src/sync/mod.rs` sha256 `7b2c14b77d2afbae973adcbd7547dff18d36e74562e42d3017b4af1804a96125`；`kernel/src/sched/mod.rs` `d5b783b48f47911a96636bed64a3ed996acd46f7f7a70330e603866ff2f57060`；`kernel/src/sched/signal.rs` `87ad9c74712aefbdffee547bd5f084380bae0b0df2a2d72d2cbac213bc2941fe`；`kernel/src/sched/user.rs` `ffd15ee8299001baf2a819203411785b8ad74838dcc027b2486abb7c4a666dd3`。
- **默认档构建**：`python tools/aurora.py build` rc=0、零警告，内核 **25,729,976 字节**（`build/build-872-default-final4.log`）。
- **handles 档最终正样本**：`python tools/aurora.py run --features handles --timeout 480` → **PASS(33)**，ELF sha256 `2ff20ca8729e2016ce97d22f3c7db85db23bad8d650895655a0648dee5757044`、**32,844,880 字节**，耗时 20.8s，`ktests: total=173 passed=173 failed=0 table_invalid=false`（`build/run-872-handles-final2.log`，串口 `build/run-038.log`）：
  - `wait 时限(P6b): d=63370898 场景1=Ok(TimedOut) elapsed=97675094 场景2=Ok(Condition) elapsed=1652635 fired 1->2 残留=0 场景3=Err(Interrupted) took=true 场景4=false elapsed=298699 took=true ⇒ true`（日志里的「场景4=false」是被测 `sleep_until` 的 `slept` 返回 false，即被信号提前唤醒；`elapsed=298699 < window_cycles(3)` 且 `took=true`）；
  - `signal: ... G(KILL拒=true STOP拒=true 待处理=true 阻塞拒=true) H(96号=true 2047号=true 越界拒=true) I(CHLD忽略=true STOP丢弃=true TERM待处理=true) K(屏蔽遮挡=true event中断=true 码-19=true wait中断=true) J(槽清=true 回收清=true 默认终止=true) ⇒ true`。
- **pipe 档最终正样本**：`python tools/aurora.py run --features pipe --timeout 480` → **PASS(33)**，ELF sha256 `5745bbb2ce8ca282f9038b40a37e130db42bf3a2452324b036951ef923fc8cb0`、**33,175,552 字节**，耗时 21.6s，`ktests: total=177 passed=177 failed=0 table_invalid=false`，`pipe-wake: 写=true 条件唤醒=true 读回=true ⇒ true`（`build/run-872-pipe2.log`，串口 `build/run-031.log`）。
- **最终源码变异 M1（`signal.rs` 去掉 `raise` 里的 `wake_blocked_task` 调用；sha256 `ad20ad88d9d11963f27f85eb16c05c24e21856969eee5cdf5dd42b0fba6140dd`）**：ELF `f9315a8530fb6a9c715f4183298375548e2591db15b53384e476afb390909f75`，QEMU **FAIL(35)**，`ktests: total=173 passed=171 failed=2`；`wait 时限(P6b): ... 场景4=true elapsed=1628827383 took=true ⇒ false`（没被信号唤醒，睡满 20 tick 才回来），并连带 `t_proc_kill` 红（9 号也失去唤醒，证明 C2 依赖该调用）；`t_wait_timeout`/`t_proc_kill` 两行 `[FAIL]`（`build/run-872-m1.log`，串口 `build/run-032.log`）。
- **最终源码变异 M2（`sync/mod.rs` 去掉 `wait_while_until` 醒来后的 `Interrupted` 分支；sha256 `ef9d7dcaee5bd60f9843d557f1accaf922ff5a45eb61d08b1d10bb068bf453fc`）**：ELF `3b1380179ad30c829cc9d08726ac23c183b86bf9b9b175b1a35251d3fc93971e`，QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，`signal: ... K(屏蔽遮挡=true event中断=false 码-19=true wait中断=true) ... ⇒ false`，`t_signal_roundtrip -> failed`（`build/run-872-m2.log`，串口 `build/run-033.log`）。
- **最终源码变异 M3（`sync/mod.rs` 去掉 `wait_while` 醒来后的 `Interrupted` 分支；sha256 `e50cbe3ee4af59e3f4667a2b5feb80df6d30a911d442865ef9221d8158857bd9`）**：ELF `fbdfe2745806ca2d67e7129bdab9c6fde568bb871ce5759a9c693ad4f8c290e8`，QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，`wait 时限(P6b): ... 场景3=Ok(false) took=true ... ⇒ false`，`t_wait_timeout -> failed`（`build/run-872-m3.log`，串口 `build/run-034.log`）。
- **最终源码变异 M4（`sched/user.rs` 的 `wait_interrupted_now` 恒返回 false；sha256 `c94e6ad5097cdd736cfd3454a725e3ca850b5b512d4932be7752e1d2107c8ef8`）**：ELF `fdb2407fcc6bcbf2dcd8f797c1c637541ba8398c37b403596b1527f05aaebfbb`，QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，`signal: ... K(屏蔽遮挡=true event中断=true 码-19=true wait中断=false) ... ⇒ false`，`t_signal_roundtrip -> failed`（`build/run-872-m4.log`，串口 `build/run-035.log`）。
- **还原复绿**：三个文件恢复为上述最终源码哈希并刷新 mtime 强制重编后，handles 档 **PASS(33)**、ktests 173/173，ELF `2ff20ca8729e…`、32,844,880 字节（`build/run-872-handles-final2.log`，串口 `build/run-038.log`；首次还原未刷 mtime 时 cargo 复用变异产物导致假的 `fdb2407f…` 失败，刷 mtime 重编后纠正）。
- **静态门禁**：`python tools/aurora.py check` → **56/56、退出 0**（`build/check-872-final.log`；`check-module-interfaces` 实测 `sched->sync=34` 并同步收紧，`check-syzkaller-desc` 在重生成号表后通过，`check-interface-change` 因 ADR-872 存在通过，`check-assembly-fresh` 通过；隔离 worktree 路径使 `heapprobe`/`auicalc` 的嵌入源码路径比主工作树多 8 字节，门禁前把主工作树 HEAD 口径的既有产物放到 worktree 的 `target/x86_64-unknown-none/debug/` 对账；夹具保持 HEAD 原字节、未提交夹具改动）。

## 迁移与回滚

- 迁移：调用 event wait / pipe 读写的用户程序需要把 `-19` 视为可重试的中断错误；旧代码若只认识非 0 即失败，行为从「睡到超时/事件」变为「更早返回 -19」，需调整重试逻辑。返回 `0` 的超时契约不变。
- 回滚：将 `kernel/src/sync/mod.rs`、`kernel/src/sched/{mod.rs,signal.rs,user.rs}`、三处 ktest、`docs/architecture/module-interfaces.toml`、`tools/syzkaller/aurora_numbers.txt` 还原到 C2 提交 `7d247e3`；撤销 ADR-872 及 ADR-858/869/870/177/GAP/ABI/手册/BACKLOG/INDEX 的本轮改动。

## 未决与未验证

1. **`sys_event_wait` 超时单位疑似既有缺陷（未修）**：`sys_event_wait` 用 `time::timer::now_us()` 的微秒绝对值算 deadline，而 `wait_while_until` 的 timer wheel 按 TSC cycles 比较 `deadline <= tsc::now()`；有限 `timeout_ms` 可能因此提前到期返回 0。C3 的 K1 用 `timeout_ms=u64::MAX`（乘法溢出后 deadline=u64::MAX）绕开该路径，只验证信号中断；该缺陷需单独的修复 ADR/切片与有限超时回归测试。
2. **阶段 C 余项（未做）**：`SIGCHLD`/wait 语义、真实作业控制（Stop/Continue 仍丢弃并计 `DROPPED`）、信号嵌套/`sigaltstack`、Core 文件；handler-active 时 `SIGKILL` 仍按 ADR-870 的 3 秒超时兜底，退出码可能为 1 而非 137；整个阶段 C 未收口。
3. **未验证**：整链 `test` 126 行矩阵、其它特性档、Miri/fuzz、多核并发信号/中断压力、真机 M7；未对「被屏蔽信号在解除屏蔽后立即打断下一次等待」做专门时序用例（K0 只验证 pending/take 口径）。
4. **工程状态**：本片在隔离 worktree `H:\aurora-os-c1` 完成，主工作树 `H:\aurora-os` 的并行未提交改动未带入；合并最新 `main` 时发现并行提交已占用 ADR-871（音乐播放器 `aui-music`），故本草案由 ADR-871 重编号为 ADR-872，实测内容不变；AOCI MCP 在本会话不可用，仓库认知索引未更新。

## 补记（2026-12-27，ADR-873——阶段 C 第四片 C4）

ADR-873 在 C3 的 `interrupt_pending` 唤醒机制之上补 `SIGCHLD`(17) 子进程收工通知：`proc_thread_exited` 只在最后一条线程退出时返回 `(parent_pid,parent_gen)`，`notify_child_exit` 先 `proc_live(pid,pgen)` 校验父槽世代再向父进程线程 `raise(17)`；父进程若阻塞在等待上会经 C3 的 `interrupt_pending` 被唤醒并按既有返回路径投递 handler 或按默认 Ignore 消费。未修改 C3 的 `EINTR` 返回码、`WaitError`/`WaitOutcome::Interrupted` 或等待优先级；`SIGCHLD` 仍不携带 siginfo/子 pid/退出码。判据与四条最终源码变异见 ADR-873。

## 补记（2026-12-27，ADR-874——阶段 C 第五片 C5）

本 ADR 未决第 2 条中的「handler-active 时 SIGKILL 仍按 ADR-870 的 3 秒超时兜底、退出码可能为 1」已由 ADR-874 解决：`signal::take_kill_pending(task)` 原子消费 9 号 pending 位，`user::deliver` 在 `active_of` 早退与普通 `take_pending` 之前先处理它，命中即 `park_fields(137)` 立即终止并计 `default_terminated`；因此 C3 的 `interrupt_pending`/`WaitError::Interrupted`/`E_INTR` 路径对 9 号仍按不可屏蔽可投递信号唤醒，返回 ring3 后由 C5 立即终止。未修改 C3 的 `EINTR` 返回码与等待优先级；`sys_event_wait` 有限超时单位缺陷仍未修。判据与变异详见 ADR-874。

## 补记（2026-12-27，ADR-875——阶段 C 第六片 C6）

本 ADR 未决第 1 条「`sys_event_wait` 超时单位疑似既有缺陷」已由 ADR-875 修复：`sched/user.rs` 复用既有 `wait_cycles`（唯一 `clock::hz()` 站点）向上取整换算成 TSC cycles，新增私有 `event_wait_deadline(timeout_ms)` 加 `tsc::now()` 得绝对截止点再交给 `wait_while_until`；未标定回 `None` 仍立即返回 `0`，极大超时溢出按 `u64::MAX` 保持无限等待（C3 K1 的 `u64::MAX` 路径继续通过）。`t_signal_roundtrip` K 段新增 K3 有限超时（20ms）回归并抓回旧微秒口径变异；未修改 C3 的 `EINTR` 返回码、等待优先级或 `WaitError` 语义。判据与变异详见 ADR-875。

## 补记（2026-12-27，ADR-876——阶段 C 第七片 C7）

本 ADR 未决第 2 条中的真实作业控制已由 ADR-876 落地最小信号层状态机：默认 Stop 进入 pending 并在返回点停进 `Blocked(STOP_TOKEN)`，SIGCONT 清 Stop 位并唤醒停止态；`raise` 的通用 `wake_blocked_task` 对停止态目标只允许默认致命动作（无 handler Terminate/Core，含 SIGKILL）触发，普通可捕获信号与 Stop 只挂 pending，不破坏 C3 的 `interrupt_pending`/`E_INTR` 语义；`block_current` 仍按本 ADR 的 `wait_interrupted` 拒睡不变。仍未做信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程父进程目标线程精确选择与 18/29 超时兜底。详见 ADR-876。

## 补记（2026-12-27，ADR-877——阶段 C 第八片 C8）

本 ADR 未决中的信号嵌套/`sigaltstack` 已由 ADR-877 落地：`SYS_SIGALTSTACK=100` 的 24 B Linux x86-64 `stack_t` ABI 与 `SA_ONSTACK`/`SA_NODEFER` flags、224 B v2 信号帧、`deliver` 允许嵌套并自动屏蔽当前信号、`sigreturn` 恢复 saved active/mask 与备用栈切换。C3 的 `interrupt_pending`、`wait_interrupted`、`E_INTR=-19`、阻塞等待优先级（Condition > Interrupted > TimedOut）与 ABI 不变；嵌套只改变 handler-active 时普通信号可再次投递，不改变待处理信号唤醒阻塞等待与 `E_INTR` 口径。仍不做 Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程目标精确选择、18/29 超时兜底与完整 `siginfo_t`/`ucontext_t`/`SA_RESTORER`；详见 ADR-877。