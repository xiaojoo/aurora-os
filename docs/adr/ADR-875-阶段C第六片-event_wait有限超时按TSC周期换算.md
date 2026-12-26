# ADR-875：阶段 C 第六片——event_wait 有限超时按 TSC 周期换算

状态：提议（草案，2026-12-27；阶段 C 第六片 C6 已实施并实测，阶段 C 其余余项未做）

关联：ADR-858（阶段 C 路线：信号屏蔽、kill 走信号、`EINTR`、`SIGCHLD`/wait）、ADR-872（C3：`EINTR` 与普通信号唤醒阻塞，发现本片所修缺陷并记入未决 1）、ADR-874（C5：handler-active 时 SIGKILL 立即终止，未决 1 仍列本缺陷）、ADR-177（信号族 67/68/69）、ADR-044（模块接口站点棘轮）、`docs/GAP-ANALYSIS-2026-12-26.md`、`docs/design/user-abi-capability.md`、`docs/Aurora OS 开发手册（企业级）V1.2.md`、`BACKLOG.md`

---

## 背景

C3（ADR-872）接入 `EINTR` 时发现 `kernel/src/sched/user.rs::sys_event_wait` 存在既有超时单位缺陷：

1. C3 之前的 `sys_event_wait` 用 `time::timer::now_us()` 的微秒绝对值算截止点：`deadline = now_us + timeout_ms * 1000`（乘法溢出才退回 `u64::MAX`）。
2. 但 `sync::wait_while_until` 把 `deadline` 原样交给 timer wheel（`sched::timer_add_for_wait` 存入 `WHEELS` 的 `TimerEntry`），`wheel_tick` 按 `deadline <= crate::tsc::now()` 比较，单位是 **TSC cycles**，不是微秒。
3. 因此有限 `timeout_ms` 算出的微秒 deadline（约 `1e6` 量级）远小于当前 TSC cycles（约 `1e9` 以上），`wheel_tick` 下一次检查就判到期，`SYS_EVENT_WAIT` 几乎立即返回 `0`，有限超时形同虚设。C3 的 K1 用 `timeout_ms = u64::MAX` 走乘法溢出成 `deadline = u64::MAX` 的路径，正好绕开有限超时，所以旧测试没有暴露。
4. `time::timer` 模块自身是另一套按微秒推进的通用定时器；`sched` 等待轮用的是 TSC cycles，两者不能混改。修复必须只改 `sys_event_wait` 交给 `wait_while_until` 的 deadline 口径，不动 wheel 或 `time::timer`。

本片只修「`sys_event_wait` 有限超时换算成 TSC 周期绝对截止点，并加有限超时回归」；真实作业控制、信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程父进程目标线程选择、18/29 超时兜底仍不在本片。

## 决策

### 1. 复用并收紧 `wait_cycles`，新增文件内 `event_wait_deadline`

- `kernel/src/sched/user.rs` 既有的 `wait_cycles(ms)`（原供 17/19 的 `wait_on_proc` 使用，内部已经持有本文件唯一的 `crate::clock::hz()` 站点）收紧为与 timer wheel 同口径：
  - 保留 `let hz = crate::clock::hz()?;` 与「未标定返回 `None`、不猜频率」；
  - 用 `u128` 做定点**向上取整**：`cycles = (ms * hz + 999) / 1000`（`saturating_mul` / `saturating_add` 防 `u128` 溢出）；
  - 超过 `u64::MAX` 时饱和为 `Some(u64::MAX)`，让极大超时等价于无限等待。
- 在 `sys_event_wait` 前新增私有 `#[cfg(feature = "handles")] fn event_wait_deadline(timeout_ms: u64) -> Option<u64>`：调 `wait_cycles(timeout_ms)?` 得到周期增量，再返回 `Some(crate::tsc::now().saturating_add(cycles))`；`u64::MAX` 经 `saturating_add` 保持 `u64::MAX`（C3 K1 的 `timeout_ms = u64::MAX` 仍为无限等待）。
- **不新增 `clock`/`time` 引用站点**：换算只经过既有 `wait_cycles`，保持 ADR-044 的 `sched->time` 环内边 29 不变（直接在 `event_wait_deadline` 里再写一次 `clock::hz()` 会把它推到 30，`check-module-interfaces` 实测拒绝）。
- `sys_event_wait` 慢路径改为调用 `event_wait_deadline(timeout_ms)`：
  - `None`（未标定）→ 直接返回 `0`，保留旧实现下「无法换算即立即按超时返回」的降级；
  - `Some(deadline)` → 仍交给既有 `q.wait_while_until(EVENT_QID, || event::ready(id), deadline)`，`Condition`/`TimedOut`/`Interrupted`/`NoCapacity` 各结局与返回码不变。
- 17/19 的 `wait_on_proc` 同步改用向上取整/饱和后的 `wait_cycles`：实际等待最多比旧向下取整晚 1 cycle，极大 `ms` 从饱和乘法后的有限值变为 `u64::MAX` 无限等待；不改变返回码或错误路径语义。
- 删除旧注释里「截止时刻用微秒（`timer::now_us()` 的刻度）」的错误说明。
- 不新增 public fn / syscall 号 / 错误码 / 锁 / rank / unsafe；不改 `module-interfaces.toml`、`clock.rs`、`sync`、timer wheel 或 `time::timer`；`sched->memory` 保持 265。

### 2. 有限超时回归（`t_signal_roundtrip` K 段新增 K3）

- `kernel/src/ktests/syscall/user.rs` 的 `t_signal_roundtrip` 在 K1 之后、K2 之前新增 K3（不新增 ktest 行，handles/pipe 总行数保持 173/177）：
  - 新建并清空 event 句柄（`SYS_EVENT_CREATE` + `SYS_EVENT_WAIT(timeout=0)` 确认返回 0）；
  - 记录当前 CPU 的 `timer_stats` 待处理数、`clock::hz()` 与 `tsc::now()`；在 `apic::with_interrupts` 内调用 `SYS_EVENT_WAIT(handle, 20)`（ms）；
  - 断言：`hz != 0`、返回值 `0`、实测 `elapsed >= ceil(20 * hz / 1000)` cycles（wheel 只能到点后才唤醒，不能提前）、等待前后 timer wheel 待处理数不变（超时后被取消、不泄漏）；关闭句柄；
  - 日志 K 段扩为五格：`K(屏蔽遮挡={} event中断={} 码-19={} wait中断={} 有限超时={}({}us))`，并把 `k_finite_ok` 纳入 `k_ok` 与最终 `ok`。
- `tools/syzkaller/aurora_numbers.txt` 由 `tools/gen_syzkaller_numbers.py` 重生成：刷新 `kernel/src/sched/user.rs` 哈希头，仍 96 条（未新增 syscall 号）。

## 备选方案

1. **修改 timer wheel 按微秒比较**：不选。wheel 是调度器共享基础设施（`sleep_until`、等待超时、其它 `wait_while_until` 调用者都按 TSC cycles 给 deadline），改口径会牵连全部调度等待与既有 ktest；只修 `sys_event_wait` 一个调用点的换算，改动面最小。
2. **在 `sys_event_wait` 里内联 `clock::hz()` 乘除**：不选。一来换算与溢出/未标定处理重复散落在 syscall 主体；二来在 `sched::user` 再写一次 `clock::hz()` 会把 ADR-044 的 `sched->time` 环内边从 29 推到 30，门禁拒绝。复用同文件已有 `wait_cycles` 的换算站点，既不增边也统一了 17/19 与 event 等待的毫秒→周期口径。
3. **未标定时用 `window_cycles(ms/10)` 等保守上界兜底**：不选。未标定意味着频率未知，任何猜测都可能把用户超时放大成秒级；保留立即返回 `0` 的既有降级并在 ADR 写明未验证。QEMU 实测路径均有标定，K3 要求 `hz != 0`。
4. **把 `timeout_ms` 换算成微秒后改用 `time::timer` 模块**：不选。`wait_while_until` 与 timer wheel 是调度阻塞唤醒链的一部分，换成另一套定时器会绕过 `Wheels` 与 `timer_del` 清理语义；本片只对齐单位。
5. **同时改 `sleep_until` 或其它等待接口的 deadline 口径**：不选。`sleep_until` 与其它调用者本来就用 TSC cycles，问题只在 `sys_event_wait` 传了微秒值；只改出错的调用点。

## 影响

- **代码**：修改 `kernel/src/sched/user.rs`（`wait_cycles` 向上取整/饱和，新增 `event_wait_deadline` 复用 `wait_cycles`，`sys_event_wait` 慢路径改用它并去掉微秒注释）、`kernel/src/ktests/syscall/user.rs`（K3 有限超时断言与 K 段第五格）、`tools/syzkaller/aurora_numbers.txt`（哈希刷新）。
- **行为**：
  - `SYS_EVENT_WAIT` 带有限 `timeout_ms > 0` 时，真实等待到接近 `timeout_ms` 才超时返回 `0`，不再把微秒 deadline 当 TSC cycles 立即到期；QEMU handles/pipe 档实测 20ms 超时约 23–24ms（受调度 tick 粒度影响）；
  - `timeout_ms == 0` 的非阻塞快路径、已有计数即取走快路径、`E_INTR`/`NoCapacity` 返回码与 `Condition > Interrupted > TimedOut` 优先级均不变；
  - `timeout_ms = u64::MAX` 仍等价无限等待（C3 K1 保持通过）；未标定环境下有限超时仍立即返回 `0`（如实记为未验证降级）。
- **ABI/日志契约**：无新 syscall 号与错误码；`t_signal_roundtrip` 日志 K 段新增第五格 `有限超时=...(...us)`；ktests 总数保持 handles 173、pipe 177；`module-interfaces.toml` 无改动。
- **基线/清单**：`sched->memory` 保持 265，`sched->time` 保持 29（未新增 clock/time 引用站点）；零新锁/rank/unsafe（unsafe 总数保持 684）；不改 Cargo workspace/宿主测试/SBOM/包数；ADR 索引 +1。
- **文档**：新增 ADR-875；ADR-858/872/874 加 C6 补记；GAP 分析、ABI 文档、开发手册、BACKLOG、INDEX 同步。

## 验收与证据（2026-12-27 实测）

- **最终源码**：`kernel/src/sched/user.rs` sha256 `c7366b35e43ac3541ad8c537a81f243f046a6a9daeff70e1406a4fa051c0bef5`；`kernel/src/ktests/syscall/user.rs` `059b3ac6b817c5bb791188cf20c7e0e7f2f79694c8e18c9bd6c01d6d81d81c6d`。
- **默认档构建**：`python tools/aurora.py build` rc=0、零警告（`warning:` 0 条），内核 **26,009,416 字节**（`build/build-875-default-final.log`）。
- **handles 档最终正样本**：`python tools/aurora.py run --features handles --timeout 480` → **PASS(33)**，ELF sha256 `8c84f9e318d7a611cb6a594e696a9b48718b58983170aa74b8289adc7c1fcb99`、**33,209,488 字节**，耗时 22.3s，`ktests: total=173 passed=173 failed=0 table_invalid=false`（`build/run-875-handles-final.log`，串口 `build/run-065.log`）：
  - `signal: ... K(屏蔽遮挡=true event中断=true 码-19=true wait中断=true 有限超时=true(26102us)) ... ⇒ true`。
- **pipe 档最终正样本**：`python tools/aurora.py run --features pipe --timeout 480` → **PASS(33)**，ELF sha256 `23644e682c3c407b8671a5a99126c815132f109edf9edcbb572017c780b27a63`、**33,544,368 字节**，耗时 22.3s，`ktests: total=177 passed=177 failed=0 table_invalid=false`，`signal:` 行 `有限超时=true(25836us)`（`build/run-875-pipe.log`，串口 `build/run-066.log`）。
- **最终源码变异 M1（`event_wait_deadline` 的基准改回 `time::timer::now_us()` 微秒口径；ELF `cceb37abf4ed3dd3db38a76eb1532a5e10fad8838987259ee38462cc683fe531`、33,210,200 字节）**：QEMU **FAIL(35)**，`ktests: total=173 passed=172 failed=1`，K 段 `有限超时=false(128us)`（`build/run-875-m1.log` / 串口 `build/run-064.log`）——精确抓回旧的微秒/周期单位错。
- **还原复绿**：`sched/user.rs` 与 `ktests/syscall/user.rs` 从备份逐字节还原并刷新 mtime 后重跑 handles/pipe 均 PASS(33)，handles 最终 ELF 与还原前一致（`8c84f9e318d7…`，`build/run-875-handles-final.log` / 串口 `build/run-065.log`）。
- **静态门禁**：`python tools/aurora.py check` → **56/56、退出 0**（`build/check-875-final.log`；`check-module-interfaces`、`check-syzkaller-desc`、`check-interface-change`、`check-assembly-fresh` 均绿）。

## 迁移与回滚

- 迁移：依赖「有限 `SYS_EVENT_WAIT` 立即返回 0」这一旧缺陷行为的调用方/测试需改为期望约 `timeout_ms` 后超时才返回 0；`timeout_ms=0`、`E_INTR`、`u64::MAX` 无限等待与有计数快路径行为不变。
- 回滚：把 `kernel/src/sched/user.rs`、`kernel/src/ktests/syscall/user.rs`、`tools/syzkaller/aurora_numbers.txt` 还原到 C5 提交 `dbcf8c0c`；撤销 ADR-875 及 ADR-858/872/874/GAP/ABI/手册/BACKLOG/INDEX 的本轮改动。

## 未决与未验证

1. **阶段 C 余项（未做）**：真实作业控制（`SIGSTOP`/`SIGCONT` 仍按 `DROPPED` 丢弃，没有真正停住/继续任务状态）；信号嵌套/`sigaltstack`；Core 文件（`Action::Core` 仍按终止处理但不写 core）；`SIGCHLD` 无 `siginfo`/子 pid/退出码，多线程父进程目标线程选择为近似实现；18/29 约 3 秒超时兜底仍保留给无法返回 ring3 的异常路径。
2. **未标定降级路径未验证**：`clock::hz()` 返回 `None` 时 `event_wait_deadline` 回 `None`，`sys_event_wait` 直接返回 `0`；QEMU ktest 运行时频率已标定，该降级分支没有独立测试；真机若在未标定时段调用 `EVENT_WAIT(timeout>0)` 会立即超时，需后续评估是否改为其它可观察错误。
3. **等待精度未量化**：K3 只断言 `elapsed >= ceil(20ms·hz)` 与不泄漏 timer 项，不断言上界；QEMU 实测约 23–24ms，受调度 tick 粒度与宿主抖动影响，未做上界/误差分布统计。
4. **未验证**：整链 `test` 126 行矩阵、其它特性档（含 `fault-kill-single-batch`）、Miri/fuzz、多核并发 `EVENT_WAIT` 有限超时与信号中断竞争压力、真机 M7。另：开发中间态曾出现一次同 ELF `c51bf213…` 下 QEMU FAIL(35)、`t_process_startup` 的 `首参=false`（run-059），同 ELF 重跑 run-061 PASS(33)，按环境形状记「不归因」；最终源码 ELF `8c84f9e3…` 的 handles/pipe 正样本未复现。
5. **工程状态**：本片在隔离 worktree `H:\aurora-os-c1` 完成（基线 C5 提交 `dbcf8c0c`），主工作树 `H:\aurora-os` 的并行未提交改动未带入；AOCI MCP 在本会话不可用，仓库认知索引未更新。
## 补记（2026-12-27，ADR-876——阶段 C 第七片 C7）

本 ADR 未决第 1 条中的真实作业控制已由 ADR-876 落地最小信号层状态机：默认 Stop（19/20/21/22）置 pending 后在 `user::deliver` 由 `sched::stop_current()` 停进 `Blocked(STOP_TOKEN)`，默认 SIGCONT 在 `raise` 清 Stop 位并唤醒停止态目标，停止态仅被默认致命动作/SIGCONT 唤醒；默认 Stop/Continue 不再计 `DROPPED`。`sys_event_wait` 有限超时换算、`E_INTR`/等待优先级与 18/29 ABI 不变；信号嵌套/`sigaltstack`、Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程目标选择与 18/29 超时兜底仍未做。详见 ADR-876。

## 补记（2026-12-27，ADR-877——阶段 C 第八片 C8）

本 ADR 未决中的「信号嵌套/`sigaltstack`」已由 ADR-877 落地：`SYS_SIGALTSTACK=100`、`SA_ONSTACK`/`SA_NODEFER`、224 B v2 信号帧与嵌套投递、`sigreturn` 恢复 saved active/mask；`sys_event_wait` 有限超时自 C6 起的 `wait_cycles` 周期换算、`timeout_ms=0` 快路径、`E_INTR=-19` 与 `Condition > Interrupted > TimedOut` 优先级不变。仍不做 Core 文件、`SIGCHLD` siginfo/子 pid/退出码、多线程目标精确选择与 18/29 超时兜底；详见 ADR-877。