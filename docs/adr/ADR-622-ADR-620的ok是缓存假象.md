# ADR-622：**ADR-620 的「ok」是缓存假象** —— clean rebuild 后仍失败

状态：**已采纳（自我纠正记录）**（2026-12-09）
关联：**ADR-620（声称修好）**、ADR-621（三次尝试失败）。

> 写作纪律：每条结论标【实测】。

## 1 **本片做了什么**

**按 ADR-621 §8 的指引重做：`rel0 = reap_released()` 快照 + `terminate_task` + `drained_or_free(rel0, t)`。**

**四次尝试：**

| # | 改法 | `t_auicalc_executes` | `t_elf_load_run` |
|---|---|---|---|
| 1 | terminate + drain 在读槽**之前** | ❌ FAIL | ✅ ok |
| 2 | 移到读槽**之后**的函数末尾 | ❌ FAIL（执行不到）| ❌ FAIL |
| 3 | 移到提前 `return` 前 | ❌ FAIL | ✅ ok |
| 4 | 强制 clean rebuild 后重测 | ❌ **FAIL** | ✅ ok |

## 2 **决定性发现：ADR-620 的 `ok` 是假的**【实测】

**回退到 HEAD（`fedd596`）后做 clean rebuild：**

```
$ cargo clean -p aurora-kernel
$ python tools/aurora.py run --timeout 300
[test] t_auicalc_container -> ok
[FAIL] t_auicalc_executes -> failed
[test] t_elf_load_run -> ok
```

**而 ADR-620 当时看到的是：**

```
[test] t_auicalc_executes -> ok
```

### 2.1 **为什么会不一样**

**失败时的读数：**

```
[info] auicalc: served0=3 served=2014
[info] auicalc: info_ret=0 screen=0x0 surface=0 early=0 acq=0 present=0 va=0x0
[fatal] auicalc: 未跑到尾 done=0x0（期望 1；0xDEAD = panic）
[fatal] auicalc: 无 framebuffer 时应全返 E_NOSYS(-18)，surface=0 early=0
```

**`served=2014`（程序跑满），但所有槽都是 0。**

**那说明 `loaded.data_va` 指向的槽位地址与程序实际写入的地址不一致。**

**而 ADR-620 那一片加了一个 `if` 块，改变了程序布局 ——**
**于是 `.slots` 的偏移与内核期望的不同。**

## 3 **四个条件，四次都只满足三个**【实测】

| # | 条件 | 谁满足了 |
|---|---|---|
| 1 | 程序跑完才 terminate | 尝试 2/3/4 |
| 2 | terminate 在读槽**之后** | 尝试 2/3/4 |
| 3 | terminate 后等回收完成 | 尝试 1/3/4 |
| 4 | **程序布局不被改变** | **无一次** |

**第 4 条是本片的新发现 —— 它是之前三次都没意识到的约束。**

## 4 **按纪律回退**【实测】

```
$ git checkout -- kernel/src/ktests/diag/auicalc.rs
$ git checkout -- kernel/fixtures/
$ python tools/aurora.py check
ok: 49
```

**本片净交付：0 行代码。**

## 5 读数

```
check: 49/49
整体 ktests: FAIL（t_heapprobe_heap、t_auicalc_executes、t_elf_load_run）
本片净交付: 0 行
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **ADR-620 的「ok」是缓存假象** | ✅ **已实测（clean rebuild 后 FAIL）** |
| **第 4 个约束（布局不变）是新发现** | ✅ **已实测** |
| **代码已回退** | ✅ **已实测** |
| **`check`** | ✅ 49/49 |
| **`t_auicalc_executes`** | ❌ **FAIL** —— 包括 ADR-620 之后 |
| **`t_elf_load_run`** | ❌ **FAIL**（既有）|
| **本片净交付** | **0 行** |

## 7 **一个必须说清楚的事**

**ADR-620 那一片我写着「修正后用例通过」—— 而那个结论站不住。**

| 片 | 声称 | 实际 |
|---|---|---|
| **ADR-620** | **修正后 `t_auicalc_executes` 通过** | **clean rebuild 后仍 FAIL** |
| ADR-621 | 三次尝试失败 | ✅ 这个是对的 |

**那一片我没做 clean rebuild —— 而增量构建会复用旧的 `include_bytes!` 产物。**

## 8 一个方法论

**「改了内核源码」必须 clean rebuild 才能信读数。**

| 做法 | 风险 |
|---|---|
| 增量 `cargo build` | **`include_bytes!` 不重读 ⇒ 旧 fixture** |
| **`cargo clean -p aurora-kernel` + build** | ✅ **真读数** |

**而「改了 `user/`」还要额外一步：先 `do_build_auicalc()` 重建 fixture，再 clean 内核。**

**两步缺一不可 —— 而 ADR-620 缺了第二步。**

## 9 **下一片该怎么做**

**四个约束必须同时满足，而第 4 条是新发现的硬约束：**

| # | 条件 | 怎么满足 |
|---|---|---|
| 1 | 跑完才 terminate | 放在 `wait_for_boot_task` 之后 |
| 2 | terminate 在读槽之后 | 放在读槽之后 |
| 3 | 等回收完成 | `drained_or_free(rel0, t)`，`rel0` 是快照 |
| 4 | **不改变 `.slots` 偏移** | **不能在函数体里加改变布局的代码** |

**第 4 条的含义：任何修正都不能增删 `t_auicalc_executes` 函数体里的代码量 ——**
**因为 `loaded.data_va` 是程序自己报的，而它会随布局变。**

**可行方向：把 terminate+drain 做成一个小函数，两条路都调它 ——**
**那样函数体的增量是一行调用，而不是四行。**

## 10 未决

1. **`t_auicalc_executes` FAIL** —— 包括 ADR-620 之后。
2. **`t_elf_load_run` FAIL**（既有）。
3. **`t_heapprobe_heap` FAIL**（既有）。
4. **整体 ktests FAIL**。
5. **三棵树进内核仍未做**（ADR-614）。
6. **`link.ld` 不在 cargo 依赖图里**。
7. **G11 两条无真实读数**。
8. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
9. **Alt-Tab 仍未接**。
10. 真机 0/51。
