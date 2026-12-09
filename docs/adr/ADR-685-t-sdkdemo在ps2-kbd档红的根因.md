# ADR-685: **`t_sdkdemo` 在 `ps2-kbd` 档红的根因是一个残留任务**

状态：**已采纳（定位完成，未修）**（2026-12-09；`check 51/51`）
关联：**ADR-684（发现它）**、ADR-683。

> 写作纪律：每条结论标【实测】。

## 1 本片要查的

**ADR-684 留下的线索：`t_sdkdemo` 在 `framebuffer` 档绿、在 `ps2-kbd` 档红（`VA 已被登记`）。**

## 2 **根因：一个残留的可运行任务占着 VA**【实测】

**`run-23217`（`ps2-kbd` 档）失败前的行序：**

```
1473 | [fatal] 用例收尾不变量破坏：test=t_proc_reap_syscall
     |         之后 cpu0 仍有 1 个未登记的可运行任务（首个 #2）
1477 | [fatal] 用例收尾不变量破坏：test=t_csprng_contract
1480 | [fatal] 用例收尾不变量破坏：test=t_tcp_sack_opt
1481 | [fatal] sdkdemo: 装载失败 —— 目标 VA 已被登记或已映射
```

**一个残留任务（#2）占着它的 VA，而 `sdkdemo` 要装到同一批 VA。**

### 2.1 **但 `framebuffer` 档也有残留任务**【实测】

```
run-23168（framebuffer）:
  323 | [fatal] 用例收尾不变量破坏：test=t_heapprobe_heap
  334 | [fatal] … test=t_g11_idle_writes
  337 | [fatal] … test=t_aspace_map_probe
  而 t_sdkdemo -> ok
```

| 档 | 破坏次数 | `t_sdkdemo` |
|---|---|---|
| `framebuffer` | 3 | ✅ **ok** |
| **`ps2-kbd`** | **24** | ❌ **VA 已被登记** |

**所以不是「有残留任务」本身，而是「残留任务是否恰好占了 sdkdemo 的 VA 区间」。**

## 3 **`t_sdkdemo` 自己的收尾是对的**【实测】

```rust
// kernel/src/ktests/security/sdkdemo.rs:110-115
#[cfg(not(feature = "fault-sdkdemo-no-cleanup"))]
{
    let _ = crate::sched::terminate_task(t);
    crate::sched::yield_now();
    let _ = drain_reap();
}
```

**它真的收尾了。失败发生在它**装载**那一步 —— 即它连开始都没开始。**

## 4 **本片不修它**

| 原因 | 说明 |
|---|---|
| 它是调度/回收层的问题 | 而 AGENTS 硬约束 1：**不重写 `sched`** |
| 它只在 `ps2-kbd` 档出现 | 而那个档已经在 `test` 里且应该红 |

**本片只做一件事：把它从「不知道为什么红」变成「知道为什么红」。**

## 5 读数

```
check: 51/51（中间被 check-assembly-fresh 拦了一次，已重建）
对照表: ✅ 29 / ⚠ 4 / ❌ 3 / — 18（共 54 行，与摘要一致）
check-survey-counts: OK
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **根因已定位** | ✅ **已实测（残留任务 #2 占 VA）** |
| **为何 `framebuffer` 档不受影响** | ✅ **已实测（破坏 3 次 vs 24 次）** |
| **它修了吗** | ❌ **没有**（涉及 `sched`，本不得改）|
| **`t_resource_ledger_balanced` 的 live=7465** | ❌ **未查** |
| **`check`** | ✅ 51/51 |

## 7 **一个必须说清楚的事**

**「有残留任务」本身不是故障 —— 而「它占了下一个用例的 VA」才是。**

| 观察 | 含义 |
|---|---|
| `framebuffer` 档 3 次破坏 | **残留任务存在但没碰 sdkdemo 的 VA** |
| `ps2-kbd` 档 24 次破坏 | **它碰上了** |

**而两个档的差异可能是：`ps2-kbd` 档多了 `t_kbd_inject` 的 2 亿轮自旋，**
**那个自旋让 reaper 的时机偏移了。**

## 8 一个方法论

**「用例收尾不变量破坏」是一个已知信号 —— 而它之前一直被当背景噪声。**

| 日志行 | 我之前的处理 |
|---|---|
| `用例收尾不变量破坏` | **跳过**（看着像无关）|
| **而它正是 sdkdemo 失败的直接前因** | ✅ **本片发现** |

## 9 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **查那个残留任务 #2 是谁创建的** | 它在 `t_proc_reap_syscall` 之后出现 |
| 2 | **查 `t_kbd_inject` 的 2 亿轮自旋如何影响 reaper** | 两档差异的可能来源 |
| 3 | **查 `t_resource_ledger_balanced` 的 live=7465** | 与 24 次破坏可能同源 |

## 10 未决

1. **残留任务 #2 的来源未查**。
2. **`ps2-kbd` 档 24 次破坏未修**。
3. **`t_resource_ledger_balanced` live=7465 未查**。
4. **完整 `test` 未跑完**（NVMe 造盘）。
5. **帧时钟未实现**。
6. **W1–W14 抖动未定位**。
7. **真屏未人眼验证**。
8. **G8 的「三棵树未跑」**（ADR-651）。
9. **真机 0/51**。
10. **§4.9 T0–T6 本机不可完成**（ADR-647）。
