# ADR-713: **`t_heapprobe_heap` 修好了** —— 两个修法必须合并，单独任一都不够

状态：**已采纳**（2026-12-09；`check 54/54`、**framebuffer 档零 FAIL**）
关联：**ADR-712（两个修法都失败）**、ADR-711、ADR-689、ADR-627。

> 写作纪律：每条结论标【实测】。

## 1 **ADR-712 为什么两个都失败**【实测】

**因为它们是两个**独立**的缺陷，而我当时只修了一个。**

| 缺陷 | 单独修它 | 结果 |
|---|---|---|
| ① 等待循环用错判据 `current_id() != 0` | ❌ | 任务还没调度就退出 |
| ② default 档里没有 boot 任务与 worker | ❌ | 用户任务没人可切 |

**两个都在时，只修任一一个都不够。**

## 2 修法（两处）

### 2.1 等待循环：看「这一个槽」，不看「全局当前任务」

```rust
// 旧（错）
while crate::sched::current_id() != 0 && …

// 新（与 auicalc.rs:181-184 同形，ADR-627）
while !matches!(
    crate::sched::state_of(hp_task),
    crate::sched::TaskState::Done | crate::sched::TaskState::Free
) && crate::tsc::now().wrapping_sub(t0) < 2_000_000_000
```

**`current_id() != 0` 在任务还没被调度时就返回 0 ⇒ 循环立即退出。**

### 2.2 spawn 前把调度器起来

```rust
crate::sched::init_boot_task();
crate::sched::start_workers();
```

**与 `t_auicalc_executes`（auicalc.rs:95-96）同一形。**

## 3 **实测：三个档的读数都变了**【实测】

| 档 | 修之前 | 修之后 |
|---|---|---|
| **`framebuffer`** | `magic=0x0` ❌ FAIL | ✅ **`magic=0x48454150 heap=0x100106000 used=64 done=1 max_pages=64`** |
| **`default`** | `served=0 magic=0x0` ❌ | **`served=16 magic=0x48454150 done=1`**（仍红，但前进了）|

### 3.1 `framebuffer` 档：**完全通过**

```
[info] heapprobe: magic=0x48454150 heap=0x100106000 used=64 done=1 max_pages=64 rounds=7
[test] t_heapprobe_heap -> ok

fails: 0        ← **零 FAIL**
```

### 3.2 `default` 档：从「一步没跑」到「只差 mmap」

```
served0=0 served=16                ← **用户任务真跑了 16 次 syscall**
magic=0x48454150 done=1            ← **程序跑完了**
heap=0x0 used=0 max_pages=0        ← 只剩 mmap 拿不到页
rounds=6                           ← 探了 6 轮
```

**而 `default` 档的 mmap 问题是另一个既有缺陷，与本片无关。**

## 4 读数

```
check: 54/54
framebuffer: 零 FAIL（t_heapprobe_heap -> ok）
auicalc: V1..V4=true W1..W17=true
diff: 22 行新增 / 4 行删除
```

## 5 **诚实边界**

| 项 | 状态 |
|---|---|
| **`framebuffer` 档修好** | ✅ **已实测（零 FAIL）** |
| **`default` 档前进了** | ✅ **已实测（served 0→16，magic 对了）** |
| **`default` 档仍红** | ❌ **mmap 拿不到页（另一既有缺陷）** |
| **`t_elf_load_run`** | ❌ **既有 FAIL（VA 已被登记）** |
| **`check`** | ✅ 54/54 |

## 6 **一个必须说清楚的事**

**ADR-712 写下「两个修法都失败了」—— 那句话对，但它不是结论。**

| 当时的结论 | 真相 |
|---|---|
| 两个假设都错 | **两个假设都对，但不够** |

**而只有把它们**合并**才能分开这两种可能。**

## 7 一个方法论

**「修了 A 仍失败」不等于「A 不是根因」—— 它可能只是不够。**

| 实验 | 错误结论 | 正确结论 |
|---|---|---|
| 加 A，仍红 | **A 无关** | **A 必要但不充分** |
| 加 A+B，绿 | — | ✅ **两个都必要** |

**而我在 ADR-712 里差点把它归为「根因不是 SMP」就停下。**

## 8 **下一步**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **查 `default` 档的 mmap 为什么拿不到页** | 那是它剩下的唯一红行 |
| 2 | **查 `t_elf_load_run`** | 另一个既有 FAIL |
| 3 | 解决 NVMe 造盘 | 判定表跑不完 |

## 9 未决

1. **`default` 档 mmap 拿不到页**（本片只把它从「一步没跑」推到「只差 mmap」）。
2. **`t_elf_load_run` 既有 FAIL**。
3. **帧时钟未实现**（设计取舍）。
4. **§4.9 / §9.1 / §9.2 本机不可完成**（ADR-647）。
5. **真机 0/51**。
6. **完整 `test` 未跑完**（NVMe 造盘）。
7. **W1–W14 抖动未定位**。
8. **真屏未人眼验证**。
9. **字库仅 10 键、无障碍树不存在**。
10. **`wrap`/`for_each_line` 仍两份实现**（ADR-522/604）。
