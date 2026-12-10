# ADR-732: **mlp 判据之后必须收干净两个实例** —— 否则把下一条用例拖死

状态：**已采纳**（2026-12-11；注入档 `verdict: FAIL / qemu-exit=35`，不再 HANG）
关联：ADR-731（挂死链定位）、ADR-722（同类：用例子任务不收场）、ADR-685/686/687（残留任务）。

## 1 缺口
`t_l0_l1_mlp` 只在 **spawn 早退**分支里 `terminate_task + drain_reap_for`（mlp.rs:69-71/99-100），
**正常判定路径直接 `return ok`** —— 两个实例（ta/tb）若没跑完（`N1 都跑完=false`），
就留下 Runnable 任务；下一条用例（链接顺序里正是 `t_lazy_as_owner`）开头
`init_boot_task(); start_workers();` 等空闲时被拖住 ⇒ **静默挂死（一行未打）**。

## 2 修法
在 `let ok = ...` 之前补 elf.rs/resource.rs 的现成形状：终止两个实例 + 各自 `drain_reap_for`，
**但不把 `drained` 并入判据**（初版并入了，整链实测 mlp 5→9 跑红——`drain_reap_for` 有 1 秒上限，
「收不干净」被算成「判据失败」，那是量具自己的账；已更正为只打日志）。

## 3 读数【实测】
```
--features handles,fault-handle-proc-count → verdict: FAIL, qemu-exit=35（此前 300s HANG）
默认档 → 108/108（mlp 不受影响）
```
这正是该注入档的期望：**注入应当干净地红，而不是把内核挂住**。

## 4 诚实边界
- 只验了这一个注入档；12 个 HANG 里其余是否同一级联，待整链核对；
- `t_l0_l1_mlp` 在链#5 的 5 跑红是否另有真因（非注入档），未查。
