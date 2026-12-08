# ADR-641：**`FrameStats.compared` 有一个可独立算出的正确值**

状态：**已采纳**（2026-12-09；`check 49/49`、**变异证红**）
关联：**ADR-640（不变式）**、ADR-638/639（对账）。

> 写作纪律：每条结论标【实测】。

## 1 **它与 ADR-640 那个不同**

| 对象 | 验的是 | 能分辨对错吗 |
|---|---|---|
| `RebuildStats`（ADR-640）| **自洽** | ❌ 只能证它们互斥且完备 |
| **`FrameStats.compared`** | **与一个独立算出的值相等** | ✅ **能** |

**而那个独立值来自 `diff` 的定义：**

```rust
// aui-core/src/lib.rs:607-629
pub fn diff(old: ViewTree, new: ViewTree, out: &mut [Diff]) -> usize {
    let n = if old.len() > new.len() { old.len() } else { new.len() };
    let cap = if out.len() < n { out.len() } else { n };
    // …
    cap
}
```

**所以正确值是 `min(max(old_len, new_len), buf_len)` —— 完全可以在测试里算出来。**

## 2 两个测试

```rust
// 一对长度 3，一对长度 5 ⇒ compared 应是 max = 5
let a = [vnode(aui_core::NodeKind::Rect, 1); 3];
let b = [vnode(aui_core::NodeKind::Rect, 1); 5];
let expect = 3usize.max(5).min(8);
assert_eq!(st.compared, expect);
```

```rust
// 缓冲只有 4，而双方都是 10 ⇒ compared 应被缓冲限住
let mut diffs = [aui_core::Diff::Same; 4];
assert_eq!(st.compared, 4);
```

**第二个测试盖的是 `cap` 那一行 —— 它是 `diff` 里最容易写错的一行。**

## 3 **变异证红**【实测】

```rust
// MUTANT: 报一个假数
st.compared = n + 1;
```

```
test tests::frame_stats_compared_equals_independently_computed_value ... FAILED
test tests::frame_no_change_is_not_dirty ... FAILED
test tests::frame_empty_trees ... FAILED
test tests::frame_only_changed_object_rebuilt ... FAILED
test tests::frame_stats_compared_is_capped_by_buffer_length ... FAILED
test tests::frame_one_change_is_dirty ... FAILED
assertion `left == right` failed
  left: 6
```

**6 个测试同时红。**

## 4 读数

```
check: 49/49
aui-render: 60 passed（原 58）
全库宿主测试: 1236
变异证红: 6 个测试同时红
```

## 5 **诚实边界**

| 项 | 状态 |
|---|---|
| **`compared` 有独立正确值** | ✅ **已实测** |
| **缓冲限住那一行也验了** | ✅ **已实测** |
| **变异证红** | ✅ **已实测（6 个）** |
| **`check`** | ✅ 49/49 |
| **它是 Aurora 真机读数吗** | ❌ **不是** |
| **`diff_keyed` 的 `compared` 一样吗** | ❌ **未验** |

## 6 **一个必须说清楚的事**

**本片验的是 `diff`（按位置），不是 `diff_keyed`。**

| 函数 | 返回值定义 | 本片 |
|---|---|---|
| `diff` | `min(max(old,new), buf)` | ✅ **已验** |
| `diff_keyed` | **另一套（按 key 对齐）** | ❌ **未验** |

**而 `frame()` 用的是 `diff`：**

```rust
let n = aui_core::diff(old_view, new_view, diffs);
st.compared = n;
```

**所以本片的结论对 `frame()` 有效，但不能推到 `diff_keyed`。**

## 7 一个方法论

**「自洽」与「与独立值相等」是两种强度完全不同的测试。**

| 形状 | 能捕获的错误 |
|---|---|
| 自洽（ADR-640）| **三个数不互斥不完备** |
| **与独立值相等（本片）** | ✅ **任何偏离正确值的错** |

**而「有一个可独立算出的正确值」是一种很强的属性 ——**
**它让那个字段从「只能看起来合理」变成「可以被判对错」。**

## 8 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **给 `diff_keyed` 也定一个可独立算出的正确值** | 它是推荐替代品，而它没有这个属性 |
| 2 | **对账 `FrameStats.widgets_updated`** | 它也进判据 |
| 3 | 对照表剩下的两个 ❌（§4.9、§9） | 它们需内核或 host-ui |

## 9 未决

1. **`diff_keyed` 的 `compared` 未验**。
2. **`FrameStats.widgets_updated` 未对账**。
3. **`ExecStats.pixels` 恒为 0**（ADR-639 未修）。
4. **三棵树进真用户程序未完成**（ADR-632）。
5. **§4.9 T0–T6 未开展**。
6. **§9.1/§9.2 迁移未开展**。
7. **`t_elf_load_run` / `t_heapprobe_heap` FAIL**（既有）。
8. **`link.ld` 不在 cargo 依赖图里**。
9. **Alt-Tab 仍未接**。
10. 真机 0/51。
