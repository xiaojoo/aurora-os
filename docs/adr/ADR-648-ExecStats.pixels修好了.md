# ADR-648：**`ExecStats.pixels` 修好了** —— 它曾恒为 0

状态：**已采纳**（2026-12-09；`check 50/50`、**变异证红**）
关联：**ADR-639（发现它是个死字段）**、ADR-634（`CountingTarget`）。

> 写作纪律：每条结论标【实测】。

## 1 ADR-639 发现的问题

```rust
// 修之前的 execute
while y < y_end.0 {
    target.fill_span(y, x0.0, x1.0, rgba);
    y += 1;
}
stats.rects = stats.rects.saturating_add(1);
// **这里没有 stats.pixels += …**
```

**它只累加 `rects` 与 `blits_skipped`，`pixels` 永远是 `default()` 的 0。**

**而它还是一个死字段 —— 没有任何代码读它。**

## 2 修法

```rust
let mut y = rect.origin.y.0;
let mut rows = 0u64;
while y < y_end.0 {
    target.fill_span(y, x0.0, x1.0, rgba);
    rows += 1;
    y += 1;
}
// **ADR-648：累加 `pixels` —— 它之前恒为 0。**
// **它与 `execute_clipped` / `execute_regions` 的同名字段口径必须一致**。
stats.pixels = stats.pixels.saturating_add(rows.saturating_mul((x1.0 - x0.0) as u64));
stats.rects = stats.rects.saturating_add(1);
```

**口径：行数 × 行宽 —— 与 `execute_clipped` 的“交集面积”同一个意思。**

## 3 **修好后测试变红了**【实测】

**因为 ADR-639 留下的是一个「守着缺陷」的测试：**

```
test tests::exec_stats_pixels_is_zero_but_real_writes_are_64 ... FAILED
assertion `left == right` failed
  left: 64
 right: 0
```

**它断言 `st.pixels == 0`，而现在是 64。**

### 3.1 那正是那个测试的用途

**ADR-639 写着：「它会在那个字段被修好时变红，提醒下一个人「你改了它，得同时改这个测试」。**

**它实现了那个预言。**

## 4 测试改成什么

```rust
#[test]
fn exec_stats_pixels_matches_real_writes() {
    let mut ct = aui_core::CountingTarget::new(&mut mt);
    let st = execute(&mut ct, &cmds);
    // **报的 == 实测的**
    assert_eq!(st.pixels, ct.pixels());
    assert_eq!(st.pixels, 64);
}
```

**从「守着缺陷」变成「对账」。**

## 5 **变异证红**【实测】

```rust
// MUTANT: 不累加
```

```
test tests::exec_stats_pixels_matches_real_writes ... FAILED
assertion `left == right` failed
  left: 0
 right: 64
```

**精确捕获。**

## 6 读数

```
check: 50/50
aui-render: 60 passed（原 59）
aui-calc: 62 passed
aui-core: 105 passed
全库宿主测试: 1241
变异证红: left 0 vs right 64
```

## 7 **诚实边界**

| 项 | 状态 |
|---|---|
| **`ExecStats.pixels` 已修** | ✅ **已实测（不再恒为 0）** |
| **与 `execute_clipped` 口径一致** | ✅ **已实测（行数×行宽）** |
| **变异证红** | ✅ **已实测** |
| **`check`** | ✅ 50/50 |
| **它现在有读取者吗** | ❌ **仍没有 —— 修了也无人用** |
| **它是 Aurora 真机读数吗** | ❌ **不是** |

## 8 **一个必须说清楚的事**

**修了一个无人读的字段，价值在哪？**

| 假如不修 | 修了 |
|---|---|
| 它恒为 0，下一个人用它时会得到假数 | ✅ **现在它是真的** |
| **而那个假数不会报错** | ✅ **而且有测试守着** |

**所以价值不在「现在有人用」，而在「下一个人用它时不会被骗」。**

## 9 一个方法论

**「守着缺陷的测试」是一种有用的形状。**

| 测试 | 它在修好时 |
|---|---|
| 正常测试 | 继续绿 |
| **守着缺陷的测试** | ✅ **变红，通知「你得同时改它」** |

**而 ADR-639 写下它时并不知道何时会被修 ——**
**但那个测试会在那一刻把「该改什么」告诉下一个人。**

## 10 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **把 `ExecStats.pixels` 接进一个真实读取者** | 否则它仍是死字段 |
| 2 | **对账 `RenderStats` 的其他字段** | `considered`/`skipped`/`rebuilt` 已验，但 `rebuilt_pct` 未验 |
| 3 | **对照表剩下的 ❌ 写成「本机不可完成」** | 它们依赖 host-ui |

## 11 未决

1. **`ExecStats.pixels` 仍无读取者**。
2. **`RebuildStats.rebuilt_pct()` 未验**。
3. **三棵树进真用户程序未完成**（ADR-632）。
4. **§4.9 T0–T6 与 §9.1 迁移本机不可完成**（ADR-647）。
5. **`t_elf_load_run` / `t_heapprobe_heap` FAIL**（既有）。
6. **`link.ld` 不在 cargo 依赖图里**。
7. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
8. **Alt-Tab 仍未接**。
9. **字库只有 10 个键**。
10. 真机 0/51。
