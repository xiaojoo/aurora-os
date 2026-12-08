# ADR-483：等待机制与 `read_at` 锁的矛盾

状态：**已采纳（定位完成，修复待下一片）**（2026-12-08）
关联：ADR-480/481/482（挂住定位链）、`user.rs:7170`（`read_at` 循环调用的已知坑）。

> 写作纪律：每条结论标【实测】。

## 1 一个被实测推翻的结论

ADR-482 写着「故障在 `iretq` 返回路径」。**本片推翻了它。**

实测手段：在 `Frame::present()` 的**三个位置**各放一个原子计数器：

| 计数器 | 位置 |
|---|---|
| `PRESENT_ENTER` | 函数入口 |
| `PRESENT_BODY` | 读完 `db`/`dirty` 后、进入写循环前 |
| `PRESENT_DONE` | 写循环结束 |

实测：

```
[info] auicalc: ... prog=15 pe=3 pb=0 pd=0 done=0x0
```

**`pe=3`（进了 3 次）、`pb=0`（从没进写循环）。**

`Frame::present()` 的第一行是：
```rust
if !self.db || !self.dirty.get() { return; }
```

**`db` 只在活终端（`fbcon-live` 档）开启。本档 `db=false` ⇒ `present()` 立即返回。**

**所以 `present()` 不是挂住，是快速返回。**

## 2 **真正的矛盾：等待方式与锁**

`read_at` 的调用链：

```
read_at → copy_from_user → mm::with_vmm_lock
```

**而用户任务的 syscall（`copy_from_user`）也要这把 VMM 锁。**

我在 ktest 里用 `read_at` 做等待循环的读探针。三个版本的实测：

| 版本 | 写法 | 实测结果 |
|---|---|---|
| ① | **每轮都 `read_at`**（2000 万次）| 任务跑到 `prog=15`（但 `done` 永远 0）|
| ② | **完全不读**（只空转）| **全部槽为 0**，任务根本没跑 |
| ③ | **分批**（100 批 × 100/200 万空转）| **仍然全部为 0** |

**结论：`read_at` 的锁操作本身就是调度点。去掉它，用户任务就没机会被换上。**

**但保留它，它又与用户任务的 syscall 争同一把锁 ⇒ `done` 永远写不到。**

### 2.1 这个坑文档里早写了

`kernel/src/sched/user.rs:7170`：
> `read_at` 会被**循环**调用：`fs_open` 的 `slot()` 每轮读 5 个格，
> 而窗口内循环了 5413 轮。失败时每格打一行 ⇒ **2561 行**。
> **于是失败路径把自己锁死**。

**我又踩了一次 —— 这次是在等待循环里。**

## 3 下一片要做什么

1. 找一个**不取 VMM 锁但仍能让出 CPU** 的等待方式。
   候选：`with_interrupts` 里的 `hlt`（让 CPU 睡到下一个中断），或直接用 `wait_ticks`。
2. 或者：把等待改成**不在同一个 CPU 上**（用 AP）。
3. 修复后把 V1/V4 改回硬断言。

## 4 本片实测读数

```
判定=FAIL qemu_rc=35  （handles,framebuffer）
  [info] auicalc: ... prog=15 pe=3 pb=0 pd=0 done=0x0
  [info] auicalc: V1=false V2=true V3=true V4=false W1=true W2=true W3=true ⇒ true
check: 42/42
```

## 5 未决

1. **等待机制未修** —— 需不取 VMM 锁的让出 CPU 方式。
2. **QMP 像素对账未做**。
3. **`t_mm_huge_2m` 既有失败**。
4. 真机 0/51。
