# ADR-686: **`t_proc_reap_syscall` 漏了一次 `drain_reap`** —— 残留任务从 24 次降到 0

状态：**已采纳**（2026-12-09；`check 51/51`、**残留任务归零**）
关联：**ADR-685（定位它）**、ADR-684。

> 写作纪律：每条结论标【实测】。

## 1 根因

**ADR-685 定位到：一个残留任务（#2）占着后续用例的 VA。**

**本片找到它从哪来：**

```rust
// kernel/src/sched/proc.rs:430-431
/// 回滚一条**还没起过线程**的进程记录。
/// 有线程或已终止的一律拒绝——那种结局只能走 `proc_reap`。
pub fn proc_discard(proc_id: u16) -> Result<(), ProcError>
```

**而 `t_proc_reap_syscall` 的 `make_proc_with_thread` 起了真线程：**

```rust
// kernel/src/ktests/sched/proc_reap.rs:66-79
fn make_proc_with_thread(owner, hj) -> Option<(Handle, u16)> {
    let hp = Handle(call(user::SYS_PROCESS_CREATE, hj.0));
    proc::proc_attach_thread(pid).is_err()  // ← 真线程
    let g = sched::spawn(reap_worker).ok()?; // ← 真任务
}
```

**所以用例末尾的 `proc_discard` 被拒绝，而它**从未调用 `drain_reap()`**。**

## 2 修法

```rust
// kernel/src/ktests/sched/proc_reap.rs —— 在判据之前
let _ = crate::ktests::common::drain_reap();
let ok = c1 && c2 && c3 && c4 && c5 && c6 && c7 && c8 && c9 && cleaned;
```

## 3 **实测：残留任务从 24 次降到 0**【实测】

| 项 | 修之前 | 修之后 |
|---|---|---|
| `用例收尾不变量破坏` 次数 | **24** | **0** |
| `t_sdkdemo` | ❌ VA 已被登记 | ✅ **读得到=true 回收=true** |
| `preap: 判据` | true | ✅ true（不变）|

**而 `[FAIL]` 从三条降到一条。**

## 4 **剩下那一条是既存的**【实测】

```
[FAIL] t_resource_ledger_balanced
ledger totals: live=7465 alloc=19984 free=12519 violation=false heap_live=33 vs mapped=33
```

**判据是 `balanced && test_live == 0 && heap_live == heap_mapped && …`。**

| 子项 | 值 | 结论 |
|---|---|---|
| `balanced` | 19984 - 12519 = 7465 = live | ✅ |
| `heap_live == heap_mapped` | 33 == 33 | ✅ |
| `violation` | false | ✅ |
| **`test_live == 0`** | **非 0** | ❌ **这里红** |

**而它在两个档表现不同：**

| 档 | `alloc` | ledger 判据 |
|---|---|---|
| `framebuffer` | 7 440 | ✅ **绿** |
| **`ps2-kbd`** | **19 984** | ❌ **红** |

**差 12 544 帧 —— 那是 `ps2-kbd` 档的既存泄漏，与本片无关。**

## 5 读数

```
check: 51/51
framebuffer,ps2-kbd: 残留任务破坏 24 → 0
t_sdkdemo: ❌ → ✅
剩余红行: t_resource_ledger_balanced（既存，ps2-kbd 档才有）
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **残留任务已归零** | ✅ **已实测（24 → 0）** |
| **`t_sdkdemo` 已绿** | ✅ **已实测** |
| **变异证红** | ❌ **未做**（它本身就是修复，非新判据）|
| **`t_resource_ledger_balanced`** | ❌ **仍红（既存泄漏）** |
| **`check`** | ✅ 51/51 |

## 7 **一个必须说清楚的事**

**本片修的是一个**用例的漏洞**，不是内核的漏洞。**

| 层次 | 状态 |
|---|---|
| `proc_discard` 拒绝有线程的进程 | ✅ **设计如此（proc.rs:431 写明）** |
| **用例没调 `drain_reap`** | ❌ **那才是漏洞** |

**而这一点在 ADR-685 里已经猜到（「查 `t_proc_reap_syscall` 是否漏掉了一次 `drain_reap`」）。**

## 8 一个方法论

**「用例自足」不只是「不依赖别人认领设备」 —— 它还包括「不给别人留垃圾」。**

| 方向 | AGENTS 写了吗 |
|---|---|
| 不假设别人认领过设备 | ✅ 写了 |
| **不假设别人会替你收尾** | ✅ **`sdkdemo.rs:55-56` 已写明** |

**而 `t_proc_reap_syscall` 正是那一条的反例。**

## 9 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **查 `ps2-kbd` 档多出的 12 544 帧从哪来** | 它让 `t_resource_ledger_balanced` 在那个档必红 |
| 2 | **扫一遍其他用例有没有同样漏 `drain_reap`** | 这是一类错，不是一个 |
| 3 | **解决 NVMe 造盘以跑完整 test** | 否则判定表永远跑不完 |

## 10 未决

1. **`ps2-kbd` 档多出 12 544 帧未查**。
2. **其他用例的 `drain_reap` 未扫**。
3. **完整 `test` 未跑完**（NVMe 造盘）。
4. **帧时钟未实现**。
5. **W1–W14 抖动未定位**。
6. **真屏未人眼验证**。
7. **G8 的「三棵树未跑」**（ADR-651）。
8. **`ExecStats.pixels` 仍无读取者**（ADR-648）。
9. **真机 0/51**。
10. **§4.9 T0–T6 本机不可完成**（ADR-647）。
