# ADR-626：**地址对账 `diff=0`，但仍然 FAIL** —— A/B 两个假设都被否定

状态：**已采纳**（2026-12-09；`check 49/49`）
关联：**ADR-623/624/625（四个假设被否定）**。

> 写作纪律：每条结论标【实测】。

## 1 终于做了那个直接实验【实测】

**前五轮都绕开了它：在程序里把 `&SLOTS` 存进一个槽，与内核的 `data_va` 对账。**

```rust
// user/auicalc/src/main.rs —— `_start` 第一件事
SLOTS.slots_addr.store(&SLOTS as *const Slots as u64, Ordering::Relaxed);
```

```rust
// kernel/src/ktests/diag/auicalc.rs
let prog_slots_addr = rd(19);   // 槽 19（magic=0 … ime_ink=18）
crate::log_info!("auicalc: 地址对账 prog=&SLOTS={:#x} kernel=data_va={:#x} diff={}", ...);
```

### 1.1 一个中途的错：槽号数错了

**第一版写了 `rd(20)` —— 读到的是越界的 0。**

```
第一版: prog=&SLOTS=0x0 kernel=data_va=0x1000c0000 diff=18446744069413797888
```

**槽号必须数对：`magic=0` … `ime_ink=18` ⇒ `slots_addr=19`。**

## 2 **修正后：`diff=0`**【实测】

```
[info] auicalc: 地址对账 prog=&SLOTS=0x1000c0000 kernel=data_va=0x1000c0000 diff=0
```

**程序自己算的 `&SLOTS` 与内核算的 `data_va` 完全相等。**

## 3 **但它仍然抖动**【实测】

```
with addr check: ok=3 fail=3 (of 6)
```

**而最关键的一组数据：**

```
FAIL | prog=&SLOTS=0x0                 kernel=0x1000c0000 diff=巨大
OK   | prog=&SLOTS=0x1000c0000          kernel=0x1000c0000 diff=0
FAIL | prog=&SLOTS=0x1000c0000          kernel=0x1000c0000 diff=0   ← **diff=0 也 FAIL**
OK   | prog=&SLOTS=0x1000c0000          kernel=0x1000c0000 diff=0
OK   | prog=&SLOTS=0x1000c0000          kernel=0x1000c0000 diff=0
FAIL | prog=&SLOTS=0x1000c0000          kernel=0x1000c0000 diff=0   ← **diff=0 也 FAIL**
```

**`diff=0` 时也会 FAIL —— 所以地址不是根因。**

## 4 **失败时的完整读数**【实测】

```
[info] auicalc: 装载成功 entry=0x100000170 data_va=0x1000c0000
[test] t_auicalc_container -> ok
[info] auicalc: served0=3 served=1739            ← **正常是 2014**
[info] auicalc: 地址对账 prog=&SLOTS=0x1000c0000 kernel=data_va=0x1000c0000 diff=0
[info] auicalc: info_ret=-18 surface=-18 early=-18   ← **syscall 正确**
[fatal] auicalc: 未跑到尾 done=0x0
[info] auicalc: V1=false V2=true（无显示档）⇒ false
[fatal] 用例收尾不变量破坏：之后 cpu0 仍有 1 个未登记的可运行任务
```

### 4.1 **三个读数同时指向同一个结论**

| 读数 | 含义 |
|---|---|
| `served=1739 < 2014` | **程序没跑完 2000 次循环** |
| `done=0x0` | **没走到 `done.store(1)`** |
| `仍有 1 个未登记的可运行任务` | **它还活着** |

**三个读数说的是一件事：内核在程序还没跑完时就去读槽了。**

## 5 **五个假设全被否定**

| # | 假设 | 否定依据 |
|---|---|---|
| 1 | 内存屏障缺失 | 加 `fence` 后抖动率不变（ADR-624）|
| 2 | 当前 CR3 不含用户页 | `read_at_refused()` 恒为 0（ADR-624）|
| 3 | TLB 陈旧映射 | `shootdown` 日志数与结果无关（ADR-625）|
| 4 | `Loaded` 无 `Drop` 导致泄漏 | 三个字段类型都有 `Drop`（ADR-625）|
| 5 | **地址不一致（A 或 B）** | **`diff=0` 且仍 FAIL（本片）** |

## 6 **剩下的根因已经呼之欲出**

**不是可见性、不是地址 —— 是「等待窗口本身不够」。**

```rust
// auicalc.rs:159-175
crate::arch::x86_64::apic::with_interrupts(|| {
    while crate::sched::user::served().wrapping_sub(served0) < 7
        && crate::tsc::now().wrapping_sub(t0) < 2_000_000_000 { ... }
    crate::tsc::spin(2_000_000);
    if !crate::sched::wait_for_boot_task(300_000_000) { ... }
});
```

**它等的是「`served` 涨 7」，而不是「程序跑完」。**

**程序要打 8 个号，但 `SYS_EXIT` 不返回 ⇒ `served` 最多 7。**
**而那 7 个号里最后一个是 `SYS_SURFACE_DESTROY`，在循环之后。**

**所以「`served` 涨 7」应该等价于「程序跑完」。**
**而 `served=1739` 说明它还在循环里 —— 那 7 个号是别的用例打的。**

**`served0` 是本用例开始时的快照，而 `served` 是全局计数器 ——**
**任何并发任务的 syscall 都会让它涨。**

## 7 读数

```
check: 49/49
地址对账: diff=0（已实测）
t_auicalc_executes: 抖动 3/6
本片净交付: 诊断代码（将回退）
```

## 8 **诚实边界**

| 项 | 状态 |
|---|---|
| **地址对账 `diff=0`** | ✅ **已实测** |
| **`diff=0` 时仍 FAIL** | ✅ **已实测** |
| **失败时 `served=1739 < 2014`** | ✅ **已实测** |
| **五个假设全被否定** | ✅ **已实测** |
| **`check`** | ✅ 49/49 |
| **等待窗口假设** | ⚠ **高度可疑，未验证** |

## 9 **一个必须说清楚的事**

**本片没修好抖动，但它把五个假设都排除了，并把剩下的方向收窄到一个。**

| 层次 | 状态 |
|---|---|
| 地址 | ✅ **已排除（diff=0）** |
| 可见性 | ✅ **已排除（fence 无效）** |
| **等待窗口** | ⚠ **剩下的唯一嫌疑** |

## 10 一个方法论

**「先做那个能一次分辨 A/B 的实验」——而我连续五轮绕开了它。**

| 轮 | 我做了什么 | 应该做什么 |
|---|---|---|
| ADR-620 | 改回读守卫 | **先对账地址** |
| ADR-621 | 改收尾顺序 | 同上 |
| ADR-622 | 归因缓存 | 同上 |
| ADR-623 | 测抖动率 | 同上 |
| ADR-624/625 | 否定四个假设 | 同上 |
| **ADR-626** | **对账** | ✅ **终于做了** |

**那个实验只需要一个字段与一行日志，而它一次就否定了 A 与 B 两个假设。**

## 11 未决

1. **等待窗口假设未验证**。
2. **`t_auicalc_executes` 抖动根因未定位**。
3. **`t_elf_load_run` FAIL**（稳定）。
4. **`t_heapprobe_heap` FAIL**（稳定）。
5. **三棵树进内核仍未做**（ADR-614）。
6. **`link.ld` 不在 cargo 依赖图里**。
7. **G11 两条无真实读数**。
8. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
9. **Alt-Tab 仍未接**。
10. 真机 0/51。
