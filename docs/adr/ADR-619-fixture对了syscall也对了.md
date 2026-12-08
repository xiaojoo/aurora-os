# ADR-619：**fixture 对了、syscall 也对了** —— 但用例仍因既有问题失败

状态：**已采纳**（2026-12-09；`check 49/49`）
关联：**ADR-618（加载修复）**、ADR-502（循环上限）。

> 写作纪律：每条结论标【实测】。

## 1 **上一片的诊断对了一半**

**ADR-618 写着：「`t_auicalc_executes` 需 `framebuffer` 特性，应加门控。」**

**实测：它已经有运行时判断（`cfg!(feature = "framebuffer")`），不需要加门控。**

```rust
let has_display = cfg!(feature = "framebuffer");
if !has_display {
    // 无显示子系统：四个号都必须明确拒绝
    let e_nosys: i64 = -18;
    let v2 = surface == e_nosys && present_early == e_nosys;
    return v1 && v2;
}
```

**所以真正的失败在 `v1`。**

## 2 **实测：改动后 syscall 行为正确了**【实测】

| 时间点 | 读数 |
|---|---|
| ADR-618 那一跑 | `surface=0 early=0` ❌ |
| **本片重跑** | **`surface=-18 early=-18` ✅** |

**`-18` = `E_NOSYS` —— 无 `framebuffer` 时四个号正确拒绝。**

```
[info] auicalc: info_ret=18446744073709551598 screen=0x0 surface=-18 early=-18 ...
[info] auicalc: V1=false V2=true（无显示档）⇒ false
```

**`V2=true` —— syscall 判据过了。**

### 2.1 **为什么 ADR-618 那一跑是 `0`**

**因为它跑的是旧镜像（`data_va=0x100080000`）。**

| 跑 | `data_va` |
|---|---|
| ADR-618 | **`0x100080000`**（旧）|
| **本片** | **`0x1000c0000`**（新）|

**镜像没重建 ⇒ 用的是旧 fixture。**

## 3 **但 `v1` 仍为 false**【实测】

```rust
let v1 = done == 1;
```

```
[fatal] auicalc: 未跑到尾 done=0x0（期望 1；0xDEAD = panic）
```

**用户程序没执行到置 `done = 1` 那一步。**

### 3.1 它是既有问题【实测】

**`git stash` 对照 HEAD：**

```
=== HEAD 状态 ===
[fatal] auicalc: 未跑到尾 done=0x0（期望 1；0xDEAD = panic）
[FAIL] t_auicalc_executes -> failed
```

**且 `main.rs:424-426` 的注释早就记着：**

> 实测：200_000 次会把程序卡死（`prog=0 done=0x0`）。
> 实测：20_000 仍然超时（`prog=25 done=0x0`）。
> 这一步只验「能拿到事件并处理」，不验「能等多久」，所以 2000 次足够。

**而本片实测：`served=2011` —— 循环跑满 2000 次退出了，但 `done` 仍是 0。**

**说明循环之后还有代码没跑到。**

## 4 **另一个既有失败**

```
[info] heapprobe: magic=0x0 heap=0x0 used=0 done=0 max_pages=0 rounds=0
[FAIL] t_heapprobe_heap -> failed
```

**HEAD 上同样失败 —— 不归因。**

## 5 读数

```
check: 49/49
t_auicalc_container: ok（ADR-618 修复）
t_auicalc_executes: FAIL（既有：done=0x0）
t_heapprobe_heap: FAIL（既有）
surface/early: 0/0 → **-18/-18**（正确的 E_NOSYS）
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **fixture 地址正确** | ✅ **已实测（`0x1000c0000`）** |
| **syscall 返 `E_NOSYS` 正确** | ✅ **已实测（`-18`）** |
| **`V2=true`** | ✅ **已实测** |
| **`check`** | ✅ 49/49 |
| **`t_auicalc_executes`** | ❌ **仍 FAIL** —— `done=0x0`（既有）|
| **`t_heapprobe_heap`** | ❌ **仍 FAIL**（既有）|
| **整体 ktests** | ❌ **FAIL** |

## 7 **一个必须说清楚的事**

**ADR-618 的诊断（「需 `framebuffer` 特性，应加门控」）是错的。**

| 我的猜测 | 实际 |
|---|---|
| 测试缺 `framebuffer` 门控 | **它已有运行时判断** |
| 应加 `#[cfg]` | **不需要** |

**而真正的失败是 `done=0x0` —— 一个与显示无关的程序行为问题。**

**我在 ADR-618 里把它归因到了错的地方。**

## 8 一个方法论

**「看到一个失败的读数」与「知道它为什么失败」是两件事。**

| 我做了 | 应该做的 |
|---|---|
| 看到 `screen=0x0 surface=0` ⇒ 猜「需要特性」 | **先读那个测试的判据定义** |
| 没读就下结论 | 读了就能看到 `has_display` 已存在 |

**而 `surface=0` 那个读数本身也是错的 —— 它来自旧镜像。**

## 9 未决

1. **`t_auicalc_executes` 的 `done=0x0`** —— 循环后的代码未跑到，根因未定位。
2. **`t_heapprobe_heap` 的 `heap=0x0`** —— 既有失败。
3. **整体 ktests 仍 FAIL**。
4. **三棵树进内核仍未做**（ADR-614）。
5. **`link.ld` 不在 cargo 依赖图里**。
6. **G11 两条无真实读数**。
7. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
8. **Alt-Tab 仍未接**。
9. **字库只有 10 个键**。
10. 真机 0/51。
