# ADR-482：内核侧全部正常，故障在 `iretq` 返回路径

状态：**已采纳（定位完成，修复待下一片）**（2026-12-08）
关联：ADR-480/481（挂住定位链）、ADR-025（`int 0x80` 入口）。

> 写作纪律：每条结论标【实测】。

## 1 结论：内核侧已经跑完

用**静态原子计数器**（不打日志）做探针，实测：

```
[info] auicalc: info_ret=32 screen=1280x800 surface=1310720 early=-4 acq=0 present=0
              va=0x100106000 pxA=0xff00ff00 pxB=0xffff0000 prog=15 trace=3 done=0x0
```

| 变量 | 值 | 含义 |
|---|---|---|
| **`trace`** | **3** | 内核已执行到「即将返回用户态」 |
| `prog` | 15 | 用户程序停在「进入 PRESENT 之前」 |

`trace` 的四个取值：`0`=未进入、`1`=进了、`2`=`present_rects` 返回、**`3`=即将返回**。

**所以 `sys_display_present` 从头到尾都正常：过了 ACQUIRE 门、解析了句柄、调了 `present_rects`、
它返回了、也算出了返回值。**

**故障在「内核返回到用户态」这一步 —— `iretq` 路径。**

## 2 **一个被实测排除的方法错误**

**第一版探针用的是 `log_info!`，结果把 HANG 提前了**：

```
判定=HANG qemu_rc=-1 用时=240.0s
```

而那一跑的日志**卡在时钟校准之后**（`0x000000d4`），**根本没走到 `auicalc`**。

**根因**：在 syscall 路径里打日志会碰串口锁 —— **探针自己引入了新的问题**。

**修法**：改用 `AtomicU64` 静态计数器（`PRESENT_TRACE`），不打任何日志。

**这是一条工具纪律**：**在 syscall / 中断上下文里不要用打日志做探针。**

## 3 **另一个真实的源码错误**

我在加进度标志时把顺序写错了：

```rust
SLOTS.release.store(25, ...);  // PRESENT 返回之后
SLOTS.present.store(ok, ...);
SLOTS.release.store(20, ...);  // ← 又写回 20，把 25 盖了
```

**修后**：`present` 先写，`release=25` 后写。

## 4 下一片要做什么

1. **查 `iretq` 路径**：`int 0x80` 是陷阱门（`trap.rs:54` 的 `ty=0x8F`），返回时**保持 IF**。
   `f.present()` 写 MMIO 可能触发中断 ⇒ 切走 ⇒ 回来时现场错乱。
2. 对照 `t_display_submit_live`：它在**内核上下文**调 `present_rects`，**不经过 iretq**，所以通。
3. 修复后把 V1/V4 改回硬断言。

## 5 本片实测读数

```
判定=FAIL qemu_rc=35  （handles,framebuffer）—— 唯一 FAIL 是既有的 t_mm_huge_2m
判定=PASS qemu_rc=33  （handles）
check: 42/42
```

## 6 未决

1. **`iretq` 返回失败未修** —— 已定位。
2. **QMP 像素对账未做**。
3. **`t_mm_huge_2m` 既有失败**。
4. 真机 0/51。
