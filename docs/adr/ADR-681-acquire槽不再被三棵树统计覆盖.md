# ADR-681: **W17 —— `acquire` 槽不再被三棵树统计覆盖**

状态：**已采纳**（2026-12-09；`check 51/51`、**三个档 W1–W17 全绿**、**变异证红**）
关联：**ADR-680（发现它）**、ADR-630（复用的起点）。

> 写作纪律：每条结论标【实测】。

## 1 缺陷

```rust
// user/auicalc/src/main.rs:903（ADR-630 写的）
if let Some(f) = f3 {
    SLOTS.acquire.store(
        (f.compared as u64) << 32 | (f.objects_rebuilt as u64),
        Ordering::Relaxed,
    );
}
```

**`acquire` 是 `SYS_DISPLAY_ACQUIRE` 的返回值（0 或负码）。**
**而这里把它写成 `compared<<32 | rebuilt` —— 两个语义完全不同。**

### 1.1 为什么只在 `ps2-kbd` 档暴露

| 档 | `handled` | 进重绘分支 | `acquire` | V4（要求 ==0）|
|---|---|---|---|---|
| `framebuffer` | 0 | 否 | 0 | ✅ |
| **`ps2-kbd`** | **3** | **是** | **`0x1000000002`** | ❌ |

**`0x1000000002` = `compared=1, rebuilt=2` —— 完全对得上。**

## 2 修法

```rust
// 新增一个槽（索引 34，`slots_addr` 从 34 移到 35）
tree3_stats: AtomicU64,

// 第 903 行改写新槽
SLOTS.tree3_stats.store(
    (f.compared as u64) << 32 | (f.objects_rebuilt as u64),
    Ordering::Relaxed,
);
```

## 3 **W17 判据**

```rust
let tree3_stats = rd(34);
crate::log_info!("auicalc: tree3_stats={:#x} acquire={}", tree3_stats, acquire);
let w17 = acquire >= 0 && acquire < (1i64 << 32);
```

**它验的是：`acquire` 必须是非负小数（不能带高 32 位）。**

## 4 **实测：三个档全绿**【实测】

```
framebuffer:         tree3_stats=0x0          acquire=0  V1..V4 全 true  W1..W17 全 true
framebuffer,ps2-kbd: tree3_stats=0x1000000002 acquire=0  V1..V4 全 true  W1..W17 全 true
default:             t_auicalc_container -> ok, t_auicalc_executes -> ok
```

**注意 `ps2-kbd` 档：`tree3_stats` 是 `0x1000000002`，而 `acquire` 是 **0** —— 两者分开了。**

## 5 **变异证红**【实测】

**把第 903 行改回写 `acquire`：**

```
[info] auicalc: tree3_stats=0x0 acquire=68719476738
[info] auicalc: V1=true V2=true V3=true **V4=false** W1..W16=true **W17=false**
```

**V4 与 W17 同时红，其余全绿。还原后复绿。**

## 6 读数

```
check: 51/51
SLOTS 字段: 34 → 35（新增 tree3_stats）
三个档: framebuffer / framebuffer,ps2-kbd / default 全绿
```

## 7 **诚实边界**

| 项 | 状态 |
|---|---|
| **槽位复用已修** | ✅ **已实测** |
| **W17 会红（变异证红）** | ✅ **已实测** |
| **三个档都通过** | ✅ **已实测** |
| **`check`** | ✅ 51/51 |
| **`framebuffer,ps2-kbd` 在 `check` 里吗** | ❌ **仍不在** |
| **还有其他槽复用吗** | ⚠ **`release` x5、`px_b` x3、`done`/`handled`/每个 `loop_*` x2 —— 未逐一审** |

## 8 **一个必须说清楚的事**

**本片只修了 `acquire` 一个槽。而它还有别的双写槽。**

| 槽 | 写次数 |
|---|---|
| `release` | **5** |
| `px_b` | 3 |
| `done` / `handled` / `loop_*` 四个 | 各 2 |

**而 `release` 写 5 次是**故意的**（ADR-480 用它当进度标志）。**

## 9 一个方法论

**「一个槽两个语义」的缺陷会一直隐形，直到有人跑那个组合。**

| 事件 | 时间 |
|---|---|
| ADR-630 复用 `acquire` | 2026-12-09 早些 |
| **ADR-680 第一次跑 `framebuffer,ps2-kbd`** | 同日 |
| **ADR-681 修它** | 同日 |

**而中间那段时间，那个组合从未被跑过。**

## 10 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **把 `framebuffer,ps2-kbd` 加进 `check`** | 否则这类缺陷永远隐形 |
| 2 | **审一遍其他双写槽** | `px_b` x3 未审 |
| 3 | 做帧时钟 | §3.2 剩余 |

## 11 未决

1. **`framebuffer,ps2-kbd` 不在 `check` 里**。
2. **其他双写槽未审**（`px_b` x3）。
3. **帧时钟未实现**。
4. **W1–W14 抖动未定位**（本片又见一次 `run-23181`）。
5. **真屏未人眼验证**。
6. **G8 的「三棵树未跑」**（ADR-651）。
7. **`ExecStats.pixels` 仍无读取者**（ADR-648）。
8. **`t_heapprobe_heap` / `t_elf_load_run` FAIL**（既有）。
9. **真机 0/51**。
10. **§4.9 T0–T6 本机不可完成**（ADR-647）。
