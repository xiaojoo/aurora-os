# ADR-756: **`task_frame` 不再把 0 当帧** —— 内核态 `#PF cr2=0x0` 的归因与两处修法

状态：**已采纳**（2026-12-13；`s2-initrd` 档实测，代码见 `kernel/src/sched/mod.rs::task_frame`
与 `kernel/src/ktests/syscall/user.rs::t_user_roundtrip`）
关联：ADR-754（保持位；本轮主线的上一片）、ADR-755（auicalc 改内核侧）、
ADR-028（M4-1：`iretq` 五个字段没有类型系统保护）、ADR-267/ADR-726（读槽与放行的语义）

## 1 现象

ADR-755 之后整链复跑（`build/chain-755.txt`，125 行 116 符合）之外，出现了一次
`EXCEPTION(39)`：`unexpected #PF rip=… cr2=0x0 err=0x0 cpu_cpl=0`，符号落在
`t_user_roundtrip` 附近。当时的判断是"罕见、可能只出现过一次"。

**全量谱系统计（`build/run-*.log`）：这个签名一共 14 次**，不是一次。
今天的两次是 `run-25341`（链里，S2 档）与 `run-25368`（当场复跑）。十二次历史的：

| 现场 | 寄存器脚印 |
|---|---|
| 19710 / 19711 / 21151 / 22072 / 22579 / 22588 | 全部 `cr2=0x0 rax=0x0 rbx=0x3 pf_stale_hits=0` |
| 22645 / 22715 / 23780 / 24187 / 24212 / 24592 | 同上，逐字相同 |
| 25341 / 25368（今天） | 同上 |

`rip` 每次都不同（`0xffffffff800076e6`、`0x8011b583`、`0x8000ba36` …），我一开始把这读成
"多个站点 ⇒ 共因"。**那条读法是错的**：链里每一行用各自的特性集构建，同一个源码点在不同
ELF 里就是不同地址；14 个 `rip` 里有 12 个是我拿**当前**的 `aurora-kernel` 去符号化的，
符号名字本身不成立。真正的同源证据是**寄存器脚印**：14/14 逐字相同。

## 2 根因【实测】

14 次的前四行现场完全同形（`run-24592`/`25341`/`25368` 逐字对照过）：

```
[info] user: eff code=… data=… kernel_stack=…            ← 判据 0b
[kill] unexpected #PF rip=0x100103000 cr2=0x100103000 err=0x15 cpu_cpl=3   ← bad 任务从数据页取指（预期）
[info] user: good frame=0xffff80003080ef38 cr2=0x100103000 […]
[fatal] unexpected #PF rip=… cr2=0x0 err=0x0 cpu_cpl=0   ← 崩在"读 bad 的帧"这一格
```

链条：

1. `t_user_roundtrip` 在 `apic::with_interrupts(|| sched::spawn_user(...))` 里建两条用户任务；
   **那个窗口里 IF 是开的**，tick 一到就能把刚建好的任务换上去。
2. `bad` 的入口故意选在数据页 ⇒ 它一跑就 `#PF(err=0x15)` ⇒ ring3 故障被杀 ⇒
   `terminate_task` 把 `s.tasks[slot].frame = 0`（`sched/mod.rs:544`）。
3. 用例的"换入之前把异常帧读回来"那段**排在 `apic::timer_start()` 之后**，于是它读到的
   `bad` 已经不是"刚 spawn 的帧"，而是**清零后的 0**。
4. `task_frame()` 当时是 `Some(frame)` **无条件**返回：0 被当成合法帧地址递出去，
   `read_volatile(0)` ⇒ `#PF cr2=0x0 err=0x0`（内核读、页不存在）⇒ `[fatal]` ⇒
   `dump_frame` + 停机 ⇒ 整个 `run` 变 `EXCEPTION(39)`。

`rax=0x0`（就是那个帧地址）、`rbx=0x3`（数组里 `("bad", bad)` 那一格）、`pf_stale_hits=0`
（**不是**探针劫持）三格与这条链条逐格对上。§1 里候选方向 ①（`PF_RESUME` 劫持）与
②（`rsp0` 残留）就此排除：14 次里 `pf_stale_hits` 全是 0。

## 3 决策（两层，各修一件事）

**契约层**（`sched::task_frame`）：`None` 的含义从"下标越界"扩成"**读不到帧**"——

```rust
if state == TaskState::Free || frame == 0 { return None; }
```

理由：`frame_rflags_of` 早就自己补了 `f == 0 ⇒ None`（同一个坑的局部绕法），这次把它提到
契约层。**0 不是帧地址**：启动上下文本来就 `frame: 0`，被回收的槽也是 0，两者都不该被解引用。
调用面只有三处，全部已按 `Option` 处理：`mm.rs:2392`（`None ⇒ u64::MAX`）、
`main.rs:2391`（只打 `{:#x?}`）、`frame_rflags_of`（`?` 之后再判 0，现在成了冗余但保留）。

**用例层**（`t_user_roundtrip`）：

- 读帧那段**挪到 `apic::timer_start()` 之前**，让"换入之前"第一次真的成立（`run-25370`：
  两帧都是 `cr2=0x0`，`rip=0x100102000 / 0x100103000`，与 spawn 写进去的逐字一致；
  修前 `run-25368` 里 `good` 那行已经是 `cr2=0x100103000`——它其实早就被换入过了）。
- 万一还是晚了一步（前一条用例留下的 tick 仍在走），`task_frame` 返回 `None` ⇒
  **降级这一行读数**（`log_warn` + `continue`），不判红也不解引用。
- 新增判据 `bad_frame_gone = sched::task_frame(bad).is_none()`，并进 `killed` 的合取：
  被杀并回收之后**必须读不到帧**。这就是新契约的证人。

## 4 读数【实测】

| 档 | 结果 | 用时 | `t_user_roundtrip` 关键行 |
|---|---|---|---|
| `s2-initrd`（`run-25370`） | **PASS(33)** | 22.0s | 两帧 `cr2=0x0`（`rip=0x100102000 / 0x100103000`）、`killed=true bad_state=Free runs=0 bad_frame_gone=true` |
| `s2-initrd`（`run-25371`） | **PASS(33)** | 34.2s | 同上 |
| `handles`（`run-25372`） | **PASS(33)** | 20.1s | 同上 |
| `fat32-probe,handles,fault-handle-proc-count`（S1 负样本，`run-25374`） | **FAIL(35)** | 22.1s | `t_user_roundtrip -> ok`；红的是 `t_handle_quota -> failed`（ADR-754 §7.1 的口径原样） |

**修前/修后的同一行对照**：`run-25368`（修前）`user: good frame=… cr2=0x100103000`
——那已经是**被换入过**的帧；`run-25370`（修后）`cr2=0x0`，是 spawn 写进去的原值。
这条差别比任何断言都直接：它说明以前那段"换入之前"其实一直在换入之后跑。

## 5 边界与没解决的

- 这条修的是"**把 0 当帧**"这一半；`spawn` 窗口里任务能被立刻换上是**既有行为**（ADR-754
  的保持位就是为了让"读完槽再收"安全，与这里不冲突）。用例侧的"换入前证词"在 tick 已在走的
  档里到底能不能保住，取决于窗口长度——所以它只降级、不判红。
- 12 条历史现场里我只逐字核对了 5 条的上下文（`24592`/`25341`/`25368`/`22645`/`23780`），
  其余 9 条核对的是寄存器脚印与"前一行是 `user: eff`"。若要更硬，得按各自档的特性集重建
  ELF 再符号化——`rip` 那一列在今天的证据里**不算证据**。
- **这条契约变更没有独立的构建开关负样本**：证人只有 `bad_frame_gone=true`（四档）与
  `task_frame` 的注释。要让它"能证红"得加一个 `fault-frame-keep-zero` 之类的特性，
  再在 `tools/aurora.py` 的 125 行表里加一行——本轮没做，记在 BACKLOG 里当未决。
  这与 ADR-754 拿 `fault-handshake-no-hold` 钉保持位那一套**不对等**，是已知的短板。
  **（2026-12-13 已补齐，见 §6 补记；判定表因此 125→126 行。）**
- 门禁 `python tools/aurora.py check` **56/56**（含 `check-ktest-frame-baseline`、
  `check-fatal-in-pass`）。

## 6 补记（2026-12-13）：构建开关负样本已补，§5 第三条短板关闭

- 特性 `fault-frame-keep-zero`（`kernel/Cargo.toml`，与 `fault-handshake-no-hold` 同形：
  `#[cfg]` 不是 `cfg!`，正常构建里整段不存在）。特性下 `task_frame` 灌回
  "下标在界内就无条件 `Some(frame)`"的旧行为，其余一字不改。
- 判定表新增行 `ADR-756零帧当帧必须红`（125→126 行）：`handles,fault-frame-keep-zero`
  期望 FAIL(35)，且必须 `t_user_roundtrip -> failed` **加**串口 `bad_frame_gone=false`
  两格同时成立，否则报 CONTENT-MISMATCH。
- 读数：负样本 `run-25555` **FAIL(35) 19.4s**（`killed=false kills=1 bad_state=Free
  runs=0 bad_frame_gone=false`，两张换入前帧仍是 spawn 原值、无 `[fatal]` ——
  红在契约证人，不是崩溃重演）；正向 `handles` `run-25556` **PASS(33) 19.4s**
  （`bad_frame_gone=true`）。门禁 56/56；整链 126 行 **118 符合 / 8 不符合**
  （新行符合；1 条 HANG 由同 ELF 单跑清除记"不归因"，7 条为 12-11 老账原样），
  详见 BACKLOG 同日段与 `build/chain-756neg-r3.txt`。
- §5 前两条（其余 9 条历史现场逐字核对、`spawn` 窗口语义）仍开着，本片未动。
