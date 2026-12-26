# ADR-869：阶段 C 第一片——Linux 信号默认动作表、不可捕获语义与信号状态清理

状态：提议（草案，2026-12-27；阶段 C 第一片 C1 已实施并实测，阶段 C 余项未做）

关联：ADR-858（阶段 C 定义：默认动作表、kill 走信号、`EINTR`、`SIGCHLD`/wait）、ADR-177（信号族 67/68/69，本片修订其「无 handler 直接丢弃」「`SIGKILL`/`SIGSTOP` 不可捕获未落地」「默认动作未做」三条）、ADR-028（`park_current` 收尾链）、ADR-071（退出码由 signal 带出）、ADR-061（槽号复用 ABA 家族）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/design/user-abi-capability.md`、`docs/Aurora OS 开发手册（企业级）V1.2.md`、`docs/architecture/module-interfaces.toml`、`BACKLOG.md`

---

## 背景

ADR-177 交付了 `SIGACTION`(67)/`SIGRETURN`(68)/`SIGMASK`(69) 与信号帧往返；ADR-858 首片让 `sigmask` 在投递路径真正生效（`take_pending` 按 `pending & !mask & !UNBLOCKABLE` 取最低位）。但 C1 之前仍有四处偏离 Linux/POSIX：

1. **无 handler 的信号一律丢弃**：`signal::raise` 对 `handler_of(task, signo) == 0` 只计 `DROPPED` 并返回，默认动作表不存在；连 `SIGCHLD`（默认忽略）和 `SIGTERM`（默认终止）都一样被丢掉。
2. **`SIGKILL`/`SIGSTOP` 可被 `sigaction` 注册 handler**：ADR-177 只在文档里写「不可捕获」，`sigaction` 与 `handler_of` 没有拦截；只有投递侧 `UNBLOCKABLE` 不看屏蔽字。
3. **断管写直接杀任务**：`fd_io` 遇到 `WriteOutcome::Broken` 时，有 SIGPIPE handler 才 `raise(13)`，否则直接 `kill_current_code(141)`，绕过了信号生成/default-action 路径。
4. **任务槽复用时信号状态可能残留**：`signal::clear_task` 已存在，但注释说 `terminate_task` 会调、实际没有任何调用者；新任务复用槽号会继承死者的 handler/pending/mask。

阶段 C 按 ADR-858 需要「先立 ADR（改 ADR-177 已定语义）；正负样本；handles 档 + 整链」。本片（C1）只收**默认动作表 + 不可捕获 + SIGPIPE 统一走信号 + 槽复用/回收清信号状态**；`kill` 18/29 改走信号、`EINTR`、`SIGCHLD`/wait、真实作业控制（Stop/Continue）仍留给 C2 之后，不在本片假装完成。

## 决策

### 1. 纯策略模块 `kernel/src/sched/sigdefault.rs`

新增零 `unsafe` 纯策略文件（`sched` 内 `pub(crate) mod sigdefault`，不碰锁/任务表/串口）：

- `pub enum Action { Terminate, Core, Ignore, Stop, Continue }`；
- `pub const NSIG: u32 = 32`、`SIGKILL = 9`、`SIGSTOP = 19`；
- `default_action(signo) -> Option<Action>` 按 Linux x86-64 `signal(7)` 的 1..=32 分类：
  - `Terminate` 14 个：`1|2|9|10|12|13|14|15|16|26|27|29|30|32`；
  - `Core` 10 个：`3|4|5|6|7|8|11|24|25|31`；
  - `Ignore` 3 个：`17|23|28`；
  - `Stop` 4 个：`19|20|21|22`；
  - `Continue` 1 个：`18`；
  - 0 或 >32 返回 `None`。
- `is_uncatchable(signo) -> bool`：仅 9/19 为真；
- `exit_code(signo) -> u32 = 128 + signo`。

新增独立宿主测试台 `crates/host-sigdefault`（`#[path = "../../../kernel/src/sched/sigdefault.rs"]` 直引内核源码、0 unsafe），8 条用例覆盖全表逐号分类、五类计数与形状、越界、退出码、`is_uncatchable` 精确集合与若干 Linux 语义钉点。

### 2. `SIGKILL`/`SIGSTOP` 不可捕获/不可忽略

- `signal::sigaction` 在 `signo == 0 || signo > NSIG` 之外增判 `sigdefault::is_uncatchable(signo)`，命中返回 `None`（syscall 层转 `E_INVALID`）。
- `signal::handler_of` 对 9/19 恒返回 0；`raise(9)` 等无 handler 路径因此按默认动作走。
- 屏蔽字仍**原样存取**（ADR-858 的 `mask_of` 读回口径不变），9/19 在 `take_pending` 侧仍不看屏蔽字 `UNBLOCKABLE`。
- **明确未做**：18/29 号 `SYS_PROCESS_KILL`/`SYS_PROC_KILL_BY_PID` 仍走原直接杀路径，不经过信号；SIGKILL 信号化通道已具备（`raise(9)` 默认终止 137），但 kill syscall 接入属 C2。

### 3. `raise` 按默认动作分流

`signal::raise(task, signo)` 保留既有边界检查与去重返回语义，之后：

- 有 handler（且非不可捕获）⇒ 照旧置 pending；
- 无 handler 时查 `default_action(signo)`：
  - `Ignore`（17/23/28）：**立即消费**、`IGNORED += 1`、不置 pending、返回 `false`；
  - `Stop`/`Continue`（18/19/20/21/22）：本片没有作业控制，按不支持丢弃、`DROPPED += 1`、不置 pending、返回 `false`（不谎称已停止/继续）；
  - `Terminate`/`Core`：置 pending，等 ring3 返回点由 `deliver` 执行默认终止。

新增计数 `IGNORED`、`DEFAULT_TERMINATED` 与 `default_ignored()`/`default_terminated()`/`note_default_ignored()`/`note_default_terminated()`；`reset_counters` 同步清零四格（`DELIVERED`/`DROPPED`/`RETURNED` 保留）。`IGNORED` 与 `DROPPED` 分开，避免「默认忽略」和「信号丢了」混成一个读数。

### 4. `deliver` 执行默认终止；`park_fields` 复用收尾链

- `user::deliver` 取走 pending 信号后：若 `handler_of(task, signo) == 0`（包括取走后并发 `sigaction(0)` 清 handler 的窗口），按 `sigdefault::default_action(signo)` 分流：
  - `Ignore` ⇒ `note_default_ignored()`，返回 `false`；
  - `Terminate`/`Core` ⇒ `note_default_terminated()` + `park_fields(&mut frame.rip, &mut frame.rflags, exit_code(signo))`，返回 `true`，**不返回用户态**；
  - `Stop`/`Continue`/`None` ⇒ `note_dropped()`，返回 `false`。
- `park_current(frame)` 改为薄壳 `park_fields(&mut frame.rip, &mut frame.rflags, 1)`；`park_fields(rip, rflags, code)` 承接原 `park_current` 的完整收尾链（`KILLS += 1`、`kill_current_code(code)`、`mark_need(self_slot())`、取落脚页、按 `CPU_IF` 写 `rflags`）。
- **`Core` 只保留分类**：本仓尚不写 core 文件，执行与 `Terminate` 同一条终止路径（退出码仍 `128+signo`），文档不宣称已产生 core dump。
- **门禁棘轮**：`park_fields` 只取 `rip/rflags` 两个字段，不在 `sched` 里新增第二处 `crate::arch::x86_64::trap::TrapFrame` 类型路径；`check-module-interfaces` 的 `sched->arch` 站点棘轮保持 **553**（若再写一遍完整类型路径会按 `arch`/`x86_64`/`trap` 三个短名各计 2 站，实测会到 556）。

### 5. SIGPIPE 统一走信号生成

`user::fd_io` 的断管写分支删除 `if handler_of(13) != 0 { raise } else { kill_current_code(141) }`，统一改成：

```text
let _ = signal::raise(task, 13);
return E_PIPE;
```

- 有 handler：pending 置位，本次 syscall 返回 ring3 时 `deliver` 投递 handler；
- 无 handler：`raise(13)` 按 `Terminate` 置 pending，返回 ring3 时 `deliver` 走默认终止，退出码 `128+13=141`，并计 `DEFAULT_TERMINATED`/`KILLS`；
- 不再在管道代码里直接杀任务，SIGPIPE 的生成、屏蔽、默认动作由信号层统一处理。

### 6. 任务槽复用与回收清信号状态

- `spawn_inner` 与 `spawn_user_inner` 在写入新任务槽后、返回前调用 `signal::clear_task(gidx)`：新任务从零 handler/pending/active/mask 开始，不继承死者状态。
- `terminate_task` 在 `RUNQ` 临界区内、**置 `TaskState::Free` 之前**调用 `signal::clear_task(task)`；清完才让槽对外可见可复用。放在锁外会留下 ABA 窗口：另一 CPU 可能已复用槽并 raise 了新信号，旧终止路径再清会把新住客状态抹掉。
- `reap()` 把 `Done`（自退出/被杀，含默认终止与断管默认杀）归化成 `Free` 的临界区内、置 Free 之前同样调用 `signal::clear_task(gi)`。第一版只在 `terminate_task` 清，J 格实测 `回收清=false` 抓出了漏口：正常退出/默认终止走的是 `Done → reap → Free`，不经 `terminate_task`；补上 reap 后 J 转 `回收清=true`。`clear_task` 本体不改：原子清 pending/active/mask 与 32 个 handler；延迟终止（`release_depth != 0` / open-lock defer）分支不提前清，等真正收槽那次走同一路径。
- 新增 `signal::clear_task` 调用不引入锁、不改变 `lock-order.md`、不新增 `unsafe`（总数保持 684）。

## 备选方案

1. **在 `raise` 里对 Terminate 直接杀任务**：不选。`raise` 可能在 syscall/内核上下文调用，且需要尊重屏蔽字与 ring3 返回点；把终止放到 `deliver` 与现有信号投递路径统一，屏蔽/去重/计数才一致。
2. **Ctrl-C/SIGTERM 无 handler 时立刻改任务状态而不经 `deliver`**：不选。会绕过 ring3 返回点、屏蔽字与 `take_pending`；保持「置 pending → 返回 ring3 时 deliver」是既有架构。
3. **为 `Core` 先生成 core 文件或额外 syscall**：不选。core dump 需要新 ABI/文件格式，本片只把默认动作分类落地，不扩大范围。
4. **让 Stop/Continue 置 pending 或改任务状态**：不选。没有作业控制/等待停止状态机，置 pending 会永远卡住或误杀；诚实计 `DROPPED`，留到后续作业控制 ADR。
5. **在 `fd_io` 断管处保留直接 `kill_current_code(141)`**：不选。那样 SIGPIPE 屏蔽/默认动作表都不经过，且退出码硬编码 141 与 `exit_code(13)` 两份真相。
6. **把 `clear_task` 留在 `terminate_task` 放锁之后**：不选。有槽复用 ABA 竞争窗口，见决策 6；必须在 Free 发布前临界区内清。
7. **`park_current` 与默认终止各复制一套收尾代码**：不选。复制容易漏 `CPU_IF`/落脚页逻辑；抽 `park_fields` 复用，且避免新增 arch 路径站点抬棘轮。

## 影响

- **代码**：新增 `kernel/src/sched/sigdefault.rs`、`crates/host-sigdefault/{Cargo.toml,src/lib.rs,tests/sigdefault.rs}`；修改 `kernel/src/sched/{mod.rs,signal.rs,user.rs}`、`kernel/src/ktests/syscall/user.rs`。
- **行为**：
  - 无 handler 的 17/23/28 立即忽略并计 `IGNORED`；无 handler 的 Terminate/Core 信号（含 9/15/PIPE=13 等）在 ring3 返回点终止当前任务，退出码 `128+signo`，计 `DEFAULT_TERMINATED`/`KILLS`；
  - 9/19 `sigaction` 拒绝，`handler_of` 恒 0；
  - 断管写不再直接杀，统一 `raise(13)` 后返回 `E_PIPE`；
  - 任务槽复用（spawn）、直接终止（terminate_task）与 Done→reap 回收都在置 Free 前清空信号状态；
  - Stop/Continue（含 SIGSTOP）仍不支持作业控制，按 `DROPPED` 丢弃；`kill` syscall 18/29 仍未信号化；`EINTR`/SIGCHLD 通知/信号嵌套未做。
- **ABI/日志契约**：无新 syscall 号、无新错误码、无新锁/rank、无新 `unsafe`；`t_signal_roundtrip` 日志行 G 段改为 `KILL拒/STOP拒/待处理`，新增 I 段与 J 段 `槽清/回收清/默认终止`；`tools/syzkaller/aurora_numbers.txt` 因 `sched/user.rs` 变化重生成表头 sha256（96 条不变）。
- **基线/清单**：workspace members 50、宿主测试包 33、基线 `tests=1644`；`docs/BASELINE.md`、`docs/baseline-snapshot.json`、SBOM 三格式已同步（`workspace_packages=50`、`external_packages=48`、`packages=98`）。
- **文档**：ADR-177 加补记；ADR-858 加 C1 补记；差距评估、ABI 文档、开发手册、BACKLOG、INDEX 同步。

## 验收与证据（2026-12-27 实测）

- **宿主测试**：`cargo test -p host-sigdefault --offline` → **8 passed / 0 failed**（`build/test-host-sigdefault-c1-final.log`）。`sigdefault.rs` sha256 `e23f24a102d799c1f87e8aafac7737165b33828fca390d54ad18beeac6b8a99c`。
- **宿主变异一（CHLD 从 Ignore 表移除）**：`17 | 23 | 28 => Ignore` 改 `23 | 28 => Ignore` → sha256 `63a694554cc8a808225b6f8a21a03ad2843fb360205cab9dfb35766afa2738a8`，rc=101，**3 passed / 5 failed**（`build/test-host-sigdefault-mut1.log`）。
- **宿主变异二（`is_uncatchable` 漏掉 SIGSTOP）**：`signo == SIGKILL || signo == SIGSTOP` 改 `signo == SIGKILL` → sha256 `0bd7ab3c1c1061d876f8e02b004ac499e97640076cc920ef946b8cdaad3e4939`，rc=101，**7 passed / 1 failed**（`uncatchable_is_exactly_sigkill_and_sigstop` 红，`build/test-host-sigdefault-mut2.log`）。
- **宿主还原复绿**：恢复原字节并刷新 mtime 后 **8 passed / 0 failed**（`build/test-host-sigdefault-after.log`）。
- **默认档构建**：`python tools/aurora.py build` rc=0、零警告，内核 **25,686,688 字节**（`build/build-869-final.log`；B6 为 25,671,048 字节，差值含 ktest 增量）。
- **handles 档 QEMU**：`python tools/aurora.py run --features handles` → **PASS(33)**，ELF `fc71ae07f4cf6608692f9fabde912078c5161b1ea9a6e84a655486aef1339c2a`、32,741,496 字节（`build/run-869-after2.log`，串口 `build/run-013.log`）：
  - `signal: ... G(KILL拒=true STOP拒=true 待处理=true) H(96号=true 2047号=true 越界拒=true) I(CHLD忽略=true STOP丢弃=true TERM待处理=true) J(槽清=true 回收清=true 默认终止=true) ⇒ true`；
  - `ktests: total=173 passed=173 failed=0 table_invalid=false`、`verdict: PASS`、`qemu-exit=33`。
- **内核变异一（放行不可捕获信号）**：`sigdefault::is_uncatchable` 改恒 `false` → `sigdefault.rs` sha256 `c36b0e7c75c42bf193d666d2aba9472825574dc9bd2d089df7af982362be3152`，QEMU **FAIL(35)**，ELF `33fc29fbdd97…`，G 格 `KILL拒=false STOP拒=false`、I 格 `STOP丢弃=false`、`ktests: total=173 passed=172 failed=1`（`build/run-869-mut1c.log`，串口 `build/run-008.log`）。
- **内核变异二（默认终止只计数不终止）**：`deliver` 的 `park_fields(...)` 改 `let _ = exit_code(signo);` → `user.rs` sha256 `994b46968dbaea795b4900a5866af1ad923d5ce41318830f078c0262cf792b12`，QEMU **FAIL(35)**，ELF `0ded905b2104…`，J 格 `槽清=true 回收清=false 默认终止=false`、`ktests: total=173 passed=172 failed=1`（`build/run-869-mut2c.log`，串口 `build/run-012.log`）。
- **内核变异三（reap 回收不清信号状态）**：`reap()` 的 `signal::clear_task(gi);` 改 `let _ = gi;` → `mod.rs` sha256 `626080d469f97cb60088effd61a6bce35a24aa0e9f4855cd82259758014c9e25`，QEMU **FAIL(35)**，ELF `132549cf5942…`，J 格 `槽清=true 回收清=false 默认终止=false`、`ktests: total=173 passed=172 failed=1`（`build/run-869-mut3.log`，串口 `build/run-010.log`）。
- **内核变异四（spawn_user 槽复用不清信号状态）**：`spawn_user_inner` 的 `signal::clear_task(gidx);` 改 `let _ = gidx;` → `mod.rs` sha256 `940752d45a658f4158271a5ec41dd7c7e3ece5168ffd33ddfc18fa960a052bfa`，QEMU **FAIL(35)**，ELF `6302d963ee50…`，J 格 `槽清=false 回收清=true 默认终止=false`、`ktests: total=173 passed=172 failed=1`（`build/run-869-mut4.log`，串口 `build/run-011.log`）。
- **内核还原复绿**：恢复 `mod.rs` 原字节（sha256 `38acd66aa5ed79da3548713acfa4bcaf5e31bce4b8d853d7c064fb88eccfe9d2`）、`user.rs`（`50dc2cae…`）与 `sigdefault.rs`（`e23f24a1…`）并刷新 mtime 后，handles 档 **PASS(33)**、ktests 173/173，ELF `fc71ae07f4cf…`（`build/run-869-after2.log`，串口 `build/run-013.log`，`J(槽清=true 回收清=true 默认终止=true)`）。
- **静态门禁**：`python tools/aurora.py check` 在本片提交树复核 **56/56、退出 0**（`build/check-869-c1.log`）。隔离 worktree 路径使 `heapprobe`/`auicalc` 的嵌入源码路径比主工作树多 8 字节，门禁前把主工作树 HEAD 口径的既有产物（874,560 / 1,810,192 字节）放到 worktree 的 `target/x86_64-unknown-none/debug/` 对账 `check-assembly-fresh`；夹具保持 HEAD 原字节、未提交夹具改动。`sched->arch` 站点棘轮实测保持 553，`check-syzkaller-desc` 在重生成号表后通过。

## 迁移与回滚

- 迁移：调用方无需改代码；原先无 handler 的 Terminate/Core 信号被丢弃，现在会在 ring3 返回点终止任务（退出码 128+signo）；依赖旧「丢弃继续跑」行为的代码应注册 handler 或屏蔽/忽略信号。`SIGPIPE` 断管写仍返回 `E_PIPE` 并加信号，行为更接近 Linux。
- 回滚：删除 `kernel/src/sched/sigdefault.rs`、`crates/host-sigdefault` 及 `sched/mod.rs` 的 `sigdefault` 声明；还原 `sched/{signal.rs,user.rs,mod.rs}` 与 `ktests/syscall/user.rs` 到 B6 提交 `bfc3b20`；移除 `module-interfaces.toml`/`crates.toml` 的 `sched/sigdefault`/`host-sigdefault` 登记与 `gen_baseline_snapshot.py`/`s1.yml`/`Cargo.toml`/`Cargo.lock` 的 `host-sigdefault`；还原基线/SBOM/号表、ADR-869/858/177/GAP/ABI/手册/BACKLOG/INDEX。

## 未决与未验证

1. **未验证**：宿主 Miri（CI 行已加 `-p host-sigdefault`）本机未跑；整链 `test` 126 行、其它特性档、fuzz、多核槽复用/信号竞争压力、真机 M7 未验证；J 格验证了默认终止真正收掉任务并计 `KILLS`/`DEFAULT_TERMINATED`、spawn 槽清、reap 回收清（含 dirty handler/mask/pending 三格），未在内核现场读回 `exit_code_recorded`（退出码由宿主 `exit_code` 表覆盖）；`terminate_task` 直接收槽路径的 `clear_task` 无独立专项负样本（J 走的是 `Done → reap` 与 spawn 路径）。
2. **阶段 C 余项（未做）**：18/29 `kill` 走信号（阻塞任务被信号唤醒）、`EINTR`、`SIGCHLD`/wait 语义、真实作业控制（Stop/Continue 仅分类后丢弃）、信号嵌套/`sigaltstack`、`SIGCHLD` 自动通知；`Core` 不写 core 文件。
3. **设计边界**：`SIGKILL`/`SIGSTOP` 不可捕获已落地，但 `kill` syscall 仍直接杀；`SIGSTOP` 在 C1 仍是 unsupported-drop，不是真停止；槽清理只清信号表，不动其他状态。
4. **并行会话**：提交继续按隔离 worktree 方式，不带入主工作树并行的 `aui-qalc`/ADR-814/ADR-868 改动。

## 补记（2026-12-27，ADR-870——阶段 C 第二片 C2）

ADR-869 未决第 2/3 条里「18/29 `kill` 走信号、阻塞任务被信号唤醒」已由 ADR-870 落地：`kill_process_threads` 对 `is_user` 任务改走 `signal::raise(9)` 并调用 `sched::wake_blocked_task`，`block_current` 对带 9 号 pending 的任务返回 `false`，等待循环回到 ring3 后由本片 `deliver` 默认动作 `park_fields(137)` 终止；18/29 等待到目标 `Free`/槽换住户再返回，保持「真收掉线程数」ABI；内部内核线程仍同步 `terminate_task_if`（带快照 id 防 ABA）。本片余项继续保留：`EINTR`、`SIGCHLD`/wait、真实作业控制、信号嵌套/`sigaltstack`、Core 文件，以及 handler-active 时 SIGKILL 的 3 秒超时兜底（退出码 1，不增 `default_terminated`）未实现。详见 ADR-870。

## 补记（2026-12-27，ADR-872——阶段 C 第三片 C3）

ADR-869 未决第 2 条中的 `EINTR` 已由 ADR-872 落地：未屏蔽待处理信号唤醒阻塞等待，`EVENT_WAIT`/pipe 阻塞读写/17/19 进程等待回新错误码 -19（`E_INTR = u64::MAX-18`，不复用 `-4`）；`WaitError/WaitOutcome::Interrupted` + `WaitOps::interrupted` 同口径接入 `block_current`；`sys_event_wait` 有限超时单位不一致疑似既有缺陷未修。仍余 `SIGCHLD`/wait、真实作业控制、信号嵌套/`sigaltstack`、Core 文件与 handler-active SIGKILL。判据与变异见 ADR-872（handles 173/173、pipe 177/177、check 56/56）。

## 补记（2026-12-27，ADR-873——阶段 C 第四片 C4）

ADR-873 在 C1 默认动作表之上补齐 `SIGCHLD`(17) 收工通知：子进程最后一条线程退出，或空进程经 18 号终止时，调度层在锁外按创建时记录的 `parent_gen` 校验父槽后向父进程线程 `raise(17)`；无 handler 按本 ADR 的 Ignore 表立即消费并计 `IGNORED`，注册了 handler 则进入 pending 并由既有投递路径跳转。判据是 `t_signal_roundtrip` L 段四格（handles 173/173、pipe 177/177 PASS(33)，四条最终源码变异 FAIL(35)，`check` 56/56），详见 ADR-873。**仍不做**：真实作业控制、信号嵌套/`sigaltstack`、Core 文件、handler-active SIGKILL、`SIGCHLD` siginfo/子 pid/退出码。

## 补记（2026-12-27，ADR-874——阶段 C 第五片 C5）

本 ADR 的 `SIGKILL` 不可捕获语义在 handler-active 场景补齐：`user::deliver` 最前面先调 `signal::take_kill_pending(task)`（`fetch_and` 原子消费 9 号位），命中即按本 ADR 的 `exit_code(9)=137` 默认动作 `park_fields` 终止并计 `default_terminated`，排在 `active_of` 不嵌套早退和普通 `take_pending` 之前；普通信号仍不嵌套。判据是 `t_signal_roundtrip` M 段（handles 173/173、pipe 177/177 PASS(33)，两条最终源码变异 FAIL(35)，`check` 56/56），详见 ADR-874。**仍不做**：真实作业控制、信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码。

## 补记（2026-12-27，ADR-875——阶段 C 第六片 C6）

`sys_event_wait` 有限超时微秒/周期单位不一致由 ADR-875 修复：私有 `event_wait_deadline(timeout_ms)` 复用既有 `wait_cycles`（标定 `clock::hz()` 唯一站点）向上取整换算成 TSC cycles 绝对截止点后交 timer wheel；未标定仍立即返回 `0`，溢出按 `u64::MAX` 保持无限等待，`E_INTR`/`NoCapacity` 与等待优先级不变；K3 有限超时回归抓回旧微秒口径。本 ADR 未决的余项（真实作业控制、信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码、18/29 超时兜底）仍未做；详见 ADR-875。

## 补记（2026-12-27，ADR-876——阶段 C 第七片 C7）

本 ADR 未决第 2/3 条中的「真实作业控制（Stop/Continue 仅分类后丢弃）」已成为最小实现：默认 Stop（19/20/21/22）由 `signal::raise` 置 pending、`user::deliver` 消费后 `sched::stop_current()` 停进 `Blocked(STOP_TOKEN)`，默认 SIGCONT 在 `raise` 清 pending Stop 位并唤醒停止态目标，SIGCONT 有 handler 时仍先继续再挂 pending 交 handler；停止态仅被默认致命动作（含 SIGKILL）或 SIGCONT 唤醒，普通可捕获信号只挂 pending；默认 Stop/Continue 不再计 `DROPPED`。仍未做信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码与 18/29 超时兜底；本实现按任务粒度，无用户态发送 SIGSTOP/SIGCONT 的 syscall 与进程组语义，详见 ADR-876。

## 补记（2026-12-27，ADR-877——阶段 C 第八片 C8）

本 ADR 未决第 2 条中的「信号嵌套/`sigaltstack`」已由 ADR-877 落地最小语义：`SYS_SIGALTSTACK=100`（Linux x86-64 24 B `stack_t`、`SS_ONSTACK/SS_DISABLE/MINSIGSTKSZ=2048`），`sigaction` 接受 `SA_ONSTACK`/`SA_NODEFER`，信号帧升级为 224 B v2 并在 `deliver` 移除 `active_of` 早退允许嵌套、`sigreturn` 校验双魔数与范围并恢复 saved active/mask；`SA_ONSTACK` 在备用栈上压帧，备用栈禁用/已在备用栈时回退普通栈。C1 的默认动作表、9/19 不可捕获（`sigaction` 拒绝/`handler_of` 恒 0）与 `clear_task` 清理口径不变（`clear_task` 同步清 `sig_flags`/备用栈）。**仍不做**：Core 文件、`SIGCHLD` siginfo/子 pid/退出码、完整 `siginfo_t`/`ucontext_t`/`SA_RESTORER`/`SA_SIGINFO`、`SIG_BLOCK`/`SIG_UNBLOCK` 与用户态 `sigaltstack` 调用入口；详见 ADR-877。
## 补记（2026-12-27，ADR-878 C9）

- `SIGCHLD` 已由 ADR-878 C9 增补内核打包 `siginfo`（最近一次子进程 pid/退出码/`CLD_EXITED`/`CLD_KILLED`）与父线程五档评分精确选择；`Action::Core` 仍只按 `Terminate` 终止，**Core 文件真正生成尚未实现**（留给 C10）。