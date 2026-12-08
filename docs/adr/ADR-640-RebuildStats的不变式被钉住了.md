# ADR-640：**`RebuildStats` 的不变式被钉住了** —— `considered == skipped + rebuilt`

状态：**已采纳**（2026-12-09；`check 49/49`、**变异证红**）
关联：**ADR-639（对账发现死字段）**、ADR-607（第三棵树）。

> 写作纪律：每条结论标【实测】。

## 1 为什么要钉它

```rust
// aui-render/src/lib.rs:534-546
s.considered += 1;
if !widgets[i].dirty {
    objects[i].rebuilt = false;
    s.skipped += 1;
    continue;
}
objects[i] = RenderObject { rect: r, rgba: c, rebuilt: true };
s.rebuilt += 1;
```

**它看起来对 —— 但「看起来对」不是一个判据。**

**而 `objects_rebuilt` 直接进 G11 判据：**

```rust
// aui-render/src/lib.rs:387
st.objects_rebuilt = rs.rebuilt;
```

**若那三个数不自洽，判据的分子就不可信。**

## 2 不变式：`considered == skipped + rebuilt`

**每一轮要么走 `skipped` 分支，要么走 `rebuilt` 分支 —— 两者互斥且完备。**

```rust
#[test]
fn rebuild_stats_satisfies_considered_eq_skipped_plus_rebuilt() {
    let mut objects = [RenderObject::default(); 4];
    let mut widgets = [aui_core::WidgetNode::default(); 4];
    // 两个脏、两个不脏
    widgets[1].dirty = true;
    widgets[3].dirty = true;
    let s = rebuild_objects(&mut objects, &widgets, &rects, &rgba);
    assert_eq!(s.considered, 4);
    assert_eq!(s.skipped, 2);
    assert_eq!(s.rebuilt, 2);
    assert_eq!(s.considered, s.skipped + s.rebuilt);
    // **且 `objects[i].rebuilt` 必须与统计一致**
    assert!(!objects[0].rebuilt);
    assert!(objects[1].rebuilt);
    assert!(!objects[2].rebuilt);
    assert!(objects[3].rebuilt);
}
```

### 2.1 **第二组断言是关键**

**光有 `considered == skipped + rebuilt` 还不够 —— 因为那三个数可以同时错而仍然自洽。**

**所以还要验 `objects[i].rebuilt` 的**位置**—— 它们必须与那些数对得上。**

## 3 **变异证红**【实测】

```rust
// MUTANT: 不累加 considered
let _ = 1;
```

```
test tests::mismatched_lengths_process_common_prefix ... FAILED
test tests::only_dirty_one_is_rebuilt ... FAILED
test tests::rebuild_stats_satisfies_considered_eq_skipped_plus_rebuilt ... FAILED
test tests::real_scene_rebuilds_few ... FAILED
assertion `left == right` failed: 只能处理共同的 2 个
  left: 0
```

**4 个测试同时红 —— 说明 `considered` 被不同角度的测试同时盯着。**

## 4 读数

```
check: 49/49
aui-render: 58 passed（原 57）
全库宿主测试: 1234
变异证红: 4 个测试同时红
```

## 5 **诚实边界**

| 项 | 状态 |
|---|---|
| **不变式已钉住** | ✅ **已实测** |
| **`objects[i].rebuilt` 位置也验了** | ✅ **已实测** |
| **变异证红** | ✅ **已实测（4 个）** |
| **`check`** | ✅ 49/49 |
| **`RenderStats` 全面对账** | ⚠ **只验了一个不变式** |
| **它是 Aurora 真机读数吗** | ❌ **不是** |

## 6 **一个必须说清楚的事**

**本片验的是「三个数自洽」，不是「它们对不对」。**

| 它能说的 | 它不能说的 |
|---|---|
| `considered`、`skipped`、`rebuilt` 互斥且完备 | **那个分类本身是不是对的** |

**而「它们对不对」需要另一个仪器 —— 那是下一片的事。**

## 7 一个方法论

**「不变式」是一种很强的测试形状 —— 它不需要知道正确值，只需要知道它们必须自洽。**

| 测试形状 | 需要知道 |
|---|---|
| 断言具体值 | **正确值是多少** |
| **断言不变式** | ✅ **只需要它们互斥且完备** |

**而不变式对「计数器类」字段尤其合适 ——**
**因为计数器的错误形状就是「少算了一个」或「多算了一个」。**

## 8 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **对账 `FrameStats.compared`** | 它是第一棵树的输出，也进判据 |
| 2 | **验 `RebuildStats.rebuilt_pct()`** | 它是一个派生值 |
| 3 | 对照表剩下的两个 ❌（§4.9、§9） | 它们需内核或 host-ui |

## 9 未决

1. **`RenderStats` 只验了一个不变式**。
2. **`FrameStats.compared` 未对账**。
3. **`ExecStats.pixels` 恒为 0**（ADR-639 未修）。
4. **三棵树进真用户程序未完成**（ADR-632）。
5. **§4.9 T0–T6 未开展**。
6. **§9.1/§9.2 迁移未开展**。
7. **`t_elf_load_run` / `t_heapprobe_heap` FAIL**（既有）。
8. **`link.ld` 不在 cargo 依赖图里**。
9. **Alt-Tab 仍未接**。
10. 真机 0/51。
