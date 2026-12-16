# ADR-761：抢占换人先快照后放锁；CI 矩阵三处偶发按主流判据收口

状态：已采纳（2026-12-16，证据来源：CI run 49843691693，qemu-matrix job 153585569779）

关联：ADR-339（定时器状态用条件门）、ADR-756（task_frame 不给零帧）、ADR-760；`docs/外部评估核实与执行记录-20261214.md` 第二十三节

## 背景

CI run `49843691693` 的 `qemu-matrix` 在 127 行中 11 行不符合，归因为三类：

1. **换人竞态（8 个 `#PF cr2=0xa0` + shootdown 超时）**：`preempt_point` 释放 RUNQ 锁后
   再读 `rq(cpu).tasks[nslot].frame`。目标任务可在 pick_next 放锁后被另一颗 CPU 的
   `terminate_task` 标 Free 并清零 frame ⇒ `context_load(resume=0)` 在 `if_patch` 写
   `0xa0(%rdi)` 触发内核页故障（run-007 crash ELF 反汇编确认）。
2. **a3-shell 收工等待挂死**：`verdict_and_exit` 里 `wait_for_task` 的超时依赖 tick 推进；
   前序用例可能把 BSP 定时器停掉，窗口永不触发（run-115）。
3. **`t_clock_uptime` 4 档失败**：LAPIC IRR 最多挂一发 tick，等 2 发时第一发可能立即兑现，
   两发只跨相位余量（实测 540~8033 µs < 10 ms 周期）。
4. **风暴行 `raise=0`**：TCG 下 6 s 预算到不了 `t_irq_ahci`（Linux 链接序里它在百来个用例之后），
   不是解析格式问题；旧版 pointer 0x 问题已由 38b9fcd 修掉。

## 决策

- `preempt_point` 在一把 RUNQ 锁内完成：复核目标仍为 Runnable、frame 非零、归属本 CPU；
  提交换人并快照 `next_as/next_slot/resume/force_if_open/prev_xsave/next_xsave`。
  复核失败则清 need 并放弃本次换人；提交后 `s.current == next`，`terminate_task` 走
  `on_cpu_now` 延迟回收，栈与 XSAVE 区直到下一次抢占点保持有效。锁外不再回读任务槽。
  `fault-if-carriage` 档保持原语义（不强制 if_open），仅快照字段。
- a3-shell 收工等待按 ADR-339 的条件门纪律：先探 `apic::timer_running()`，未运行才
  `timer_start()`，等完还原为 stop。为此把已在 `apic.rs` 存在的 `timer_running` 登记进
  `docs/architecture/module-interfaces.toml` 的 public_api（仍是 `pub(crate)`，不扩大可见性）。
- `t_clock_uptime` 改为观测 3 发 tick：最多一发为入口前挂起，下界仍为 1 个完整 tick 周期，
  上界为窗口 cycles + 2 个 tick 周期 + 1 µs；不弱化成只查单调。
- 风暴行预算上限放宽到 `STORM_TIMEOUT=60`，并在 `do_run` 增加可选的 `early_stop`：
  增量数 trace 中 `ahci_irq_raise`，到 2×`STORM_FLOOR` 即杀 QEMU；最终判定仍由
  `check_storm` 对整份文件重新解析，不拿早停计数当判据。

## 备选方案

- 锁外重读 frame 但加内存屏障/重试：不能关闭窗口，不选。
- 在 `terminate_task` 里等待目标 CPU 完成换入：需要跨 CPU 同步，引入新锁序，不选。
- a3-shell 无条件 `timer_start` 不还原：不遵守条件门纪律，不选。
- 风暴解析放宽或改为只判 HANG：会削弱边沿/投递对账，不选。

## 影响

- 正面：消除 `resume=0` 换入；a3-shell 不再依赖前序定时器状态；uptime 判据对 pending tick 稳健；
  风暴行在慢 TCG 与不同链接序下都有确定性到达注入点的机会，同时日志量有界。
- 负面/代价：抢占临界区多了几次字段拷贝（无额外分配/锁）；风暴失败路径最长等 60 s；
  `aurora.py` `do_run` 多一个可选参数，默认路径行为不变。
- 接口：`module-interfaces.toml` 补登记 `apic::timer_running`，无新 `unsafe`，无 ABI 变化。

## 验收与负样本

- 本地：`cargo check` 对 `irq-sticky-pxis`、`fault-if-carriage`、`a3-shell,s5-stress` 均 0 警告；
  `python tools/aurora.py check` 全绿；默认档 TCG 实跑 PASS（8.5 s）；
  `irq-sticky-pxis` 风暴跑 4.4 s 早停，`check_storm` 得 raise=投递=边沿=26293 ≥ 10000。
- 负样本：`fault-if-carriage` 档语义保持不变（不强制 if_open）；风暴若从未到注入点，
  60 s 后仍因 raise < 10000 判红，不会静默通过。
- CI：重跑 qemu-matrix 期望 127/127 全符合（待本提交后的 run 确认）。

## 迁移与回滚

纯内核/工具脚本改动，无数据格式与 ABI 迁移。若 CI 出现新回归，可按三处独立回退：
调度快照、a3-shell 定时器、uptime 判据、风暴早停互不依赖；回滚接口登记同时删 ADR 对应行。

## 未决

- run-018 的 `t_preempt_round_robin` shootdown 超时 `base=[0,0,0,0] acks=[0,0,0,0]` 是否同根因，
  待后续复跑与 AP 状态取证确认。
- 阶段 1「126/126 连续 200 次」与阶段 2 剩余项不在本 ADR 范围。
