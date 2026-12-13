# ADR-755: **auicalc 也改内核侧握手** —— 删掉 400M 自旋，保持位由 spawn 置、读完槽后放

状态：**已采纳**（2026-12-13；默认档 / `framebuffer` / `framebuffer,ps2-kbd` 三档实测，
代码见 `kernel/src/ktests/diag/auicalc.rs` 与 `user/auicalc/src/main.rs`）
关联：**ADR-754（机制本身：保持位）**、**ADR-726（被取代的那条：用户侧自旋等放行）**、
ADR-751（同一形状的第一次教训：mlprobe 在 fault 档撞 120s）、ADR-722（收场必须真回收）、
ADR-627（等任务状态而不是等全局计数器）、ADR-061（`resident` 不挡 reaper）

## 1 缺口

ADR-726 让 auicalc 在 `done.store(1)` 之后**有界自旋**等用例把 `done` 改写成 2 放行。
那条修法在默认档 12/12 全绿，但它和 ADR-751 是**同一个形状**：

- 用户侧没有任何办法证明"我写完了、但请你先别收我"，只能烧 CPU 等；
- 等不到就撞超时（ADR-751 在 mlp 的四条负样本行上实测 120s HANG）；
- 而"读到一半被 reaper 收走"的那条红（ADR-725 的 `用户页无映射`）本来就不是用户程序能防的。

ADR-754 把 mlprobe / heapprobe 的这条自旋换成了内核侧保持位之后，auicalc 就是全仓最后一处
用户侧自旋握手（`auicalc`/`mlprobe`/`heapprobe` 三家里只剩它）。

## 2 决策

- **产品**（`user/auicalc`）：`done.store(1)` 之后**直接 `SYS_EXIT`**。自旋、上限、放行约定全部删掉。
- **用例**（`diag/auicalc.rs`）：`spawn_user` 改 `spawn_user_held`；删掉两处
  `write_at(data_va + 12*8, 2)`；收场改成与 `diag/mlp.rs::retire` 同一个两步 ——
  先 `release_task`（**只有它能把保持位放掉**：程序自退出后槽已是 `Free`，
  `terminate_task` 直接返回 false），再 `terminate_task`（程序若没被调度到 / 中途崩了，
  由它收干净），最后 `drain_reap_for`。
- 等待循环一个字没动：仍然等 `Done | Free`（ADR-627）。

**为什么这样安全**：快照时任务要么还没被调度（`Runnable`，页一定在），要么已经 `Free` 但**被保持位挡在 `reap` 之外**（ADR-754 §3 的确定抢占点），两种情况下 `.slots` 都还在原位。

## 3 读数【实测】

| 档 | 结果 | 用时 | 关键行 |
|---|---|---|---|
| `handles` | **PASS(33) ×3** | 19.3–19.4s | `spawned t=2 held=true`、`done=0x1`、`收尾 放行=true owned=0 drained=true` |
| `framebuffer` | **PASS(33) ×2** | 20.6–20.8s | `V1..W17 全 true`、`present=307200`、`放行=true drained=true` |
| `framebuffer,ps2-kbd` | FAIL(35)，**红的是 `t_kbd_inject`** | 49.8s | auicalc 自身 `W1..W17 全 true`、`放行=true drained=true` |
| `ps2-kbd` | FAIL(35)，红的是 `t_kbd_inject` + 既有的 `done=0x0` | 110s | 见 §5 |

`framebuffer` 是这一片最要紧的一档：它把 auicalc 的**全部显示域判据**（W1–W17）在保持位下重跑了一遍，
全 true —— 说明"读槽改到内核侧"没有动到上屏与合成那条路径。

## 4 与 ADR-726 的关系

ADR-726 §3 的三条约定（程序不自退、用例读完后放行、握手用 `done` 槽本身）**第 1、2 条被本 ADR 取代**：
程序自退，放行改成内核侧的 `release_task`；第 3 条（握手信号用 `done` 槽）**不再需要** ——
保持位是内核自己的状态，不借用户槽传话。ADR-726 §1/§2（两条被否的修法）与 §4 的读数仍然有效，
它们记的是"为什么不能窗口里读槽 / 为什么不能复用 `resident`"，与本 ADR 不冲突。

## 5 没解决、且**不是**这一片造成的

- **`ps2-kbd` 档 auicalc `done=0x0`**：程序停在 `prog=25`（PRESENT 返回之后、输入循环里）。
  这是 ADR-626 那一族的老问题，**修前修后一模一样**（修前 `run-25116`、修后 `run-25224` 都是
  `prog=25 done=0x0`）。差别只有一条：**保持位让用例在程序死后仍读得到槽** ——
  修前读到全 0，修后读到 `prog=25`，能把"死在哪一步"钉下来。
- **`t_kbd_inject` 今天在本机恒红**（`窗口内没收到按键`，stats `(0,1,0,…)` 前后不动）。
  **已用 stash 做过单变量 A/B**：把本片改动整体 stash 掉重跑，`ps2-kbd` 94.8s 红在同一句、
  `framebuffer,ps2-kbd` 50.5s 红在同一句 ⇒ 这是**宿主 QMP 注入**那一侧的事（已知 C 族红行），
  与本片无关。顺带记一条读数：`t_kbd_inject` 的窗口是 200M 轮自旋，收不到键时**本身就值约 90s**
  （TCG），所以"用时突然翻五倍"的第一嫌疑应该是它，而不是被测代码变慢。

## 6 接口变更

无。`spawn_user_held` / `release_task` / `held_of` 都是 ADR-754 已登记的能力，本 ADR 只新增调用点。
