# ADR-722: **`t_elf_load_run` 的红结在 auicalc 用例不收场** —— 14 条映射挂在 `Done` 的任务名下

状态：**已采纳**（2026-12-10；默认档 **108/108、PASS(33)**；`check 55/55`）
关联：**ADR-721（把原因拆开，才让这条失败自己说出 `VaReserved`）**、ADR-718（"顺序决定红绿"）、
ADR-715/716（把"后一个报 VA 已占"误判成前一个用例的错 —— 方向对、无仪器）、ADR-487（显示档的收尾）、
ADR-098（`elf.rs` 早就有的收尾形状）。

> 写作纪律：每条结论标【实测】。

## 1 **结论一句话**

**不是内核回收路径坏了，是这条用例收场时把任务连同它名下的 14 条映射留在了 `Done` 状态。**
下一个 `load`（默认档就是 `t_elf_load_run`）来要同一段 VA ⇒ `VaReserved` ⇒ 红。
在 `t_elf_load_run` 排在它前面的档里，同一份代码是绿的 —— **ADR-718 §3 那个"顺序"的物理来源**。

## 2 **事实链**【实测】

| # | 事实 | 证据 |
|---|---|---|
| 1 | ADR-721 把原因拆开后，默认档的失败行是 `目标 VA 落在已登记的保留里` | `run-23490` |
| 2 | `t_auicalc_executes` 的等待循环等到 **`Done \| Free`** 就退出 | `diag/auicalc.rs` 的循环条件 |
| 3 | **`Done` 还没被 reaper 收**：`owned.n > 0`，14 条映射（2+9+2 段 + 栈）仍挂在任务名下 | §3 的持有者链 |
| 4 | **无显示档（默认档走的就是它）根本没有 `terminate_task`**，直接 `return v1 && v2;` | 改动前的源码 |
| 5 | 显示档调了 `terminate_task`，但**不等回收**（没有 `drain_reap_for`） | 改动前的源码 |
| 6 | 于是紧随的 `t_elf_load_run` 立刻撞上 ⇒ `VaReserved` | `run-23490` 两行相邻 |

**持有者链**：`load()` 的 `owned`（14 条 `Mapping`，每块 ≤16 页的贪心分块）→
`spawn_user(…, loaded.owned)` → `Task.owned` → **任务进入 `Done` 但 reaper 还没跑** ⇒ 没人 drop。
`MAX_OWNED = 24`、14 < 24 ⇒ **不是容量溢出**；`terminate_task`/`release_owned` 的路径本身是对的
（ADR-244 的 id 校验也在），**只是这条用例从来没走到它**。

## 3 **修法：把收场当成与装载同等的义务**

新增 `retire_task(t)`（`diag/auicalc.rs`）：

```rust
fn retire_task(t: usize) -> bool {
    let _ = crate::sched::terminate_task(t);
    let drained = crate::ktests::common::drain_reap_for(t);
    crate::log_info!("auicalc: 收尾 保留={} owned={} drained={}",
        crate::mm::reservation_count(), crate::sched::owned_of(t), drained);
    drained
}
```

两个返回点都并入判定（无显示档 `v1 && v2 && retired`；显示档 `v2 && v3 && w1..w3 && retired`）。
**收不了场就是红** —— 那是真问题，不该靠下一个用例撞上才暴露。

## 4 **读数**【实测】

```
默认档（连跑两次）：
  [info] auicalc: 收尾 保留=12 owned=0 drained=true
  [test] t_auicalc_executes -> ok
  [test] t_elf_load_run -> ok          ← 挂了一整天的这条
  判定=PASS qemu_rc=33                 ← 两次一致
  ktests: total=108 passed=108 failed=0

fs-rw 档：
  [test] t_elf_load_run -> ok
  [test] t_auicalc_executes -> ok      （收尾 保留=22 owned=0 drained=true）
  ktests: total=206 passed=205 failed=1
  唯一红格：t_lazy_as_owner —— 既有间歇，**不是本片引入**（12-08 的 run-22792…22804 与
            链#2 的 run-23459/23473 里同一格都红过；run-23252/23383 里它是绿的）

check：55/55、rc=0
```

**顺带修好的**：fs-rw 档从 **205/203（2 红）→ 206/205（1 红）** ——
`t_heapprobe_heap` 与 `t_user_sse` 那两条 `VaTaken` 与 elf_load 同因，跟着一起好了。

## 5 **诚实边界**

| 项 | 状态 |
|---|---|
| 默认档 108/108 PASS | ✅ **已实测（连跑两次）** |
| fs-rw 的 elf_load / auicalc 绿 | ✅ **已实测** |
| `t_lazy_as_owner` 的间歇 | ❌ **未修**（既有，另案） |
| nvme 档 auicalc 的 `done=0`（读用户页被拒那族） | ❌ **未修**，本片只保证收场 |
| framebuffer 档 | ❌ **未验**（ADR-480 的 present 挂住仍在） |
| 整链重跑 | ❌ **未做**（新基线未建；137 行里 `VaTaken` 族应随之大幅收敛，但没量） |
| 真机 | ❌ 0/51 |

## 6 **一个方法论**

**「等到任务结束」不等于「账回基线」。** 装载是义务，收场也是 —— `elf.rs` 早就写了
`terminate_task` 收尾，这条漏了，而它的后果总是落在**下一个**用例头上。

ADR-715 一开始就猜"前一个用例不收尾"，方向是对的；它猜错的是**哪一个前一个**、以及**为什么**。
ADR-718 用全绿跑证明了 warn 是噪声，ADR-721 让失败行说出 `VaReserved`，本片顺着这句话
一步就找到了持有者。**三片加起来的成本，比继续在 warn 行里猜低得多。**

## 7 未决

1. **`t_lazy_as_owner` 间歇**（12-08 起）未查。
2. **nvme 档 auicalc `done=0`**（ADR-624/626 同族）未查。
3. **13 个 HANG 跑**未归因（ADR-718 §6）。
4. **framebuffer 档未验**；**整链未重跑**。
5. **CI 的 miri 撞 6 小时上限**（BACKLOG §CI 补记），未改 workflow。
6. **真机 0/51**、**§4.9 / §9.1 / §9.2 本机不可完成**（ADR-647）。
7. **帧时钟未实现**；**W1–W14 抖动未定位**；**真屏未人眼验证**；**字库仅 10 键、无障碍树不存在**。
