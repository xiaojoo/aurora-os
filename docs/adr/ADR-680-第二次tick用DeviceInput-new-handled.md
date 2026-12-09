# ADR-680: **第二次 tick —— 用 `DeviceInput::new(handled)` 避开抢队列**

状态：**已采纳**（2026-12-09；`check 51/51`、**三个档 W1–W16 全绿**）
关联：**ADR-679（七次失败）**、ADR-678（`DeviceInput`）。

> 写作纪律：每条结论标【实测】。

## 1 突破：先验花括号平衡，再编译

**ADR-679 七次失败里四次是语法。本片加了一道前置检查：**

```python
def depth(src):
    d = 0
    for ch in src:
        if ch == "{": d += 1
        elif ch == "}":
            d -= 1
            if d < 0: return -1
    return d

assert depth(t2) == 0, "unbalanced!"
```

**每次写文件前都断言它为 0。事实上本片五步全部一次通过。**

## 2 五步改动

| # | 改动 |
|---|---|
| 1 | `DeviceInput` 从 unit struct 改为带 `consumed`/`sent` 两个字段 |
| 2 | `poll()` 从读队列改为报 `consumed` 数 |
| 3 | 原块改用 `DeviceInput::new(0)` |
| 4 | 在 `SLOTS.handled.store(handled)` **之后**追加第二次 tick |
| 5 | W15/W16 改成按 `ps2-kbd` 分两路 |

## 3 **实测：三个档全绿**【实测】

```
framebuffer:           V1..V4 全 true，W1..W16 全 true
framebuffer,ps2-kbd:   V4=false（既有槽位复用），W1..W16 全 true
default:               t_auicalc_container -> ok, t_auicalc_executes -> ok
```

### 3.1 `ps2-kbd` 档的新形状

```
[info] auicalc: 预置按键=3个
[info] auicalc: loop tick1 inputs=3 deferred=1 tr1.presented=0 fired*10+tr2.presented=11
[info] auicalc: W15=true W16=true
```

**`inputs=3, deferred=1` —— 这是「有输入 ⇒ 推迟合成」的真实形状。**

## 4 **发现一个真实缺陷：槽位复用**【实测】

**`ps2-kbd` 档 `V4=false`，因为 `acq=68719476738` = `0x1000000002`。**

```rust
// user/auicalc/src/main.rs:903（ADR-630）
if let Some(f) = f3 {
    SLOTS.acquire.store(
        (f.compared as u64) << 32 | (f.objects_rebuilt as u64),
        Ordering::Relaxed,
    );
}
```

**`acquire` 槽被复用成「三棵树对比统计」。**

| 档 | `handled` | 进重绘分支 | `acquire` 槽 | V4 |
|---|---|---|---|---|
| `framebuffer` | 0 | 否 | 0 | ✅ |
| **`ps2-kbd`** | **3** | **是** | **`0x1000000002`** | ❌ |

**而 `0x1000000002` = `compared=1, rebuilt=2` —— 完全对得上。**

### 4.1 为什么之前没发现

**`check` 里的 `ps2-kbd` 跑是 `do_run(["ps2-kbd"])` —— 不含 `framebuffer`。**
**所以它不走显示路径，`V4` 根本不被求值。**

| 档 | 在 `check` 里 | 会暴露吗 |
|---|---|---|
| `ps2-kbd` 单独 | ✅ 有 | ❌ 无显示路径 |
| **`framebuffer,ps2-kbd`** | ❌ **没有** | ❌ **隐形** |

## 5 读数

```
check: 51/51
unsafe: total 935 → 933（U5 237→235，因 poll 去掉两个 syscall）
framebuffer: W1..W16 全 true
framebuffer,ps2-kbd: W1..W16 全 true，V4=false
default: 三次连跑全过（prog=-18）
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **第二次 tick 已加** | ✅ **已实测** |
| **`ps2-kbd` 档 W15/W16 绿** | ✅ **已实测** |
| **三个档都通过** | ✅ **已实测** |
| **`check`** | ✅ 51/51 |
| **`acquire` 槽复用** | ❌ **未修（本片发现，下片修）** |
| **`framebuffer,ps2-kbd` 不在 `check` 里** | ❌ **隐形缺口** |

## 7 **一个必须说清楚的事**

**`V4=false` 不是本片引入的 —— 它是 ADR-630 复用 `acquire` 槽的后果。**

**而它之前不可见，因为没有人跑过 `framebuffer,ps2-kbd` 这个组合。**

**本片为了验 W15/W16 的双形状才跑它 —— 然后碰上了它。**

## 8 一个方法论

**「先验花括号平衡」让七次失败变成五步一次通过。**

| 做法 | 结果 |
|---|---|
| ADR-679（直接改）| **7 次全败** |
| **ADR-680（先验再写）** | ✅ **5 步全过** |

**而那个检查只有 7 行。**

## 9 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **修 `acquire` 槽复用** | V4 在 `ps2-kbd` 档必然红 |
| 2 | **把 `framebuffer,ps2-kbd` 加进 `check`** | 否则类似缺陷永远隐形 |
| 3 | 做帧时钟 | §3.2 的剩余 |

## 10 未决

1. **`acquire` 槽复用未修**。
2. **`framebuffer,ps2-kbd` 不在 `check` 里**。
3. **帧时钟未实现**。
4. **W1–W14 抖动未定位**（`run-23159` 与本片同形）。
5. **真屏未人眼验证**。
6. **G8 的「三棵树未跑」**（ADR-651）。
7. **`ExecStats.pixels` 仍无读取者**（ADR-648）。
8. **`t_heapprobe_heap` / `t_elf_load_run` FAIL**（既有）。
9. **真机 0/51**。
10. **§4.9 T0–T6 本机不可完成**（ADR-647）。
