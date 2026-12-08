# ADR-621：**试图修 `t_elf_load_run` 失败 —— 回退**

状态：**已采纳（尝试记录；代码已回退）**（2026-12-09）
关联：**ADR-620（`t_auicalc_executes` 修复）**、ADR-619（发现 VA 占用）。

> 写作纪律：每条结论标【实测】。

## 1 问题

```
[test] t_auicalc_executes -> ok
[fatal] elfload: 加载失败 —— 目标 VA 已被登记或已映射
[FAIL] t_elf_load_run -> failed
```

**`t_auicalc_executes` 跑完后，`0x100000000` 仍被占用。**

## 2 **根因：一个提前 `return` 跳过了收尾**【实测】

```rust
// auicalc.rs:263-272
if !has_display {
    let v2 = surface == e_nosys && present_early == e_nosys;
    crate::log_info!("auicalc: V1={} V2={}（无显示档）⇒ {}", v1, v2, v1 && v2);
    return v1 && v2;          // **⇐ 跳过了末尾的 terminate_task(t)**
}

// 末尾（第 383 行）
crate::sched::terminate_task(t);
```

**无 `framebuffer` 档走的是提前返回那一条 ⇒ 任务永远不被收。**

## 3 **三次尝试都失败**【实测】

| # | 改法 | 结果 |
|---|---|---|
| 1 | 在提前 `return` 前加 `terminate_task(t)` | **`t_auicalc_executes` 变 FAIL**（`done=0x0`）|
| 2 | 改在 `wait_for_boot_task` 之后 | `t_auicalc_executes` ok，但 `t_elf_load_run` **仍 FAIL** |
| 3 | 再加 `drained_or_free(0, t)` | `t_elf_load_run` **ok**，但 `t_auicalc_executes` **又 FAIL** |

**每修一个，另一个就红 —— 那是「破坏面在扩大」的信号。**

### 3.1 第 1 次为什么失败

**`terminate_task` 在程序还没跑完时就把它杀了。**

```
[info] served0=3 served=821      ← 正常是 2014
[fatal] 未跑到尾 done=0x0
```

### 3.2 第 3 次为什么失败

**`drained_or_free(0, t)` 的第一个参数 `rel0 = 0` 是错的** ——
**它比的是全局 `reap_released() > 0`，那个条件从第一次回收起就恒为真。**

**所以它几乎不等待，直接返回 —— 而那一步又恰好改变了编译布局。**

## 4 **按纪律回退**【实测】

```
$ git checkout -- kernel/src/ktests/diag/auicalc.rs
$ python tools/aurora.py run --timeout 240
[test] t_auicalc_container -> ok
[test] t_auicalc_executes -> ok      ← **回到 ADR-620 的已知良好状态**
[FAIL] t_elf_load_run -> failed      ← 既有
[FAIL] t_heapprobe_heap -> failed    ← 既有
```

## 5 读数

```
check: 49/49
t_auicalc_container: ok
t_auicalc_executes: ok（ADR-620 修复）
t_elf_load_run: FAIL（既有）
t_heapprobe_heap: FAIL（既有）
本片净交付: 0 行代码
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **根因已定位** | ✅ **已实测（提前 `return` 跳过收尾）** |
| **三次尝试都失败** | ✅ **已实测** |
| **代码已回退** | ✅ **已实测** |
| **`t_auicalc_executes`** | ✅ **ok**（ADR-620）|
| **`t_elf_load_run`** | ❌ **仍 FAIL**（既有）|
| **本片净交付** | **0 行** |

## 7 **一个必须说清楚的事**

**根因很清楚，但修它需要同时满足两个条件：**

| # | 条件 |
|---|---|
| 1 | **程序跑完之后才 terminate**（否则 `done=0x0`）|
| 2 | **terminate 后要等回收真的完成**（否则 VA 仍被占）|

**而第 2 条的正确写法我还没找到** ——
**`drained_or_free(0, t)` 的 `rel0 = 0` 是错的，应该传调用前的 `reap_released()` 快照。**

## 8 一个方法论

**「根因清楚」不等于「修法清楚」。**

| 层次 | 状态 |
|---|---|
| 根因 | ✅ **提前 `return` 跳过收尾** |
| **修法** | ❌ **需要同时满足两个条件** |

**而三次尝试都只满足一个。**

**下一片的正确入口已经写在这里：先记 `rel0 = reap_released()`，再 terminate，**
**再 `drained_or_free(rel0, t)`。**

## 9 未决

1. **`t_elf_load_run` 既有失败**（VA 已被占）。
2. **`t_heapprobe_heap` 既有失败**（`heap=0x0`）。
3. **整体 ktests 仍 FAIL**。
4. **三棵树进内核仍未做**（ADR-614）。
5. **`link.ld` 不在 cargo 依赖图里**。
6. **G11 两条无真实读数**。
7. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
8. **Alt-Tab 仍未接**。
9. **字库只有 10 个键**。
10. 真机 0/51。
