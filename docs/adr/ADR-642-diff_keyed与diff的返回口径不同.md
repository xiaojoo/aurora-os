# ADR-642：**`diff_keyed` 与 `diff` 的返回口径不同**

状态：**已采纳**（2026-12-09；`check 49/49`、**变异证红**）
关联：**ADR-641（`FrameStats.compared`）**、ADR-580（`diff_keyed`）。

> 写作纪律：每条结论标【实测】。

## 1 **ADR-641 只验了 `diff`，本片验 `diff_keyed`**

**而它们的口径不同 —— 而那一点我之前不知道。**

| 函数 | 路径 | 返回值 |
|---|---|---|
| `diff` | 唯一 | `min(max(old.len, new.len), buf)` |
| **`diff_keyed`** | **两边都无 key** | **退化到 `diff`** ⇒ 同上 |
| **`diff_keyed`** | **有 key** | **`min(new.len, buf)`** |

```rust
// aui-core/src/lib.rs:689
let cap = if out.len() < new.len() { out.len() } else { new.len() };
```

**注意它只看 `new.len()` —— 不看 `old.len()`。**

### 1.1 为什么那是对的

**`diff_keyed` 的输出下标对齐**新树**。**

**而被删除的旧节点在 `out` 里没有位置 —— 它们必须单独数：**

```rust
// aui-core/src/lib.rs:742-746
/// **ADR-580**：旧树里有、新树里找不到的 key 数**（即 `Removed` 的个数）。
///
/// **为什么要单独一个函数**：`diff_keyed` 的输出下标对齐**新树**，
/// 所以被删除的旧节点在 `out` 里**没有位置**。它们必须单独数。
pub fn removed_count(old: ViewTree, new: ViewTree) -> usize {
```

**所以 `min(new.len, buf)` 是对的 —— 因为输出就是新树的一个子集。**

## 2 两个新测试

```rust
#[test]
fn diff_keyed_no_keys_returns_min_of_max_like_diff() {
    let a = [… key: 0 …; 3];
    let b = [… key: 0 …; 5];
    let n = diff_keyed(ViewTree::new(&a), ViewTree::new(&b), &mut out);
    // **① 无 key ⇒ 与 diff 一致**
    assert_eq!(n, 3usize.max(5).min(8));
}

#[test]
fn diff_keyed_with_keys_returns_min_of_new_len() {
    let a = [… key: 1 …; 5];
    let b = [… key: 1 …; 2];
    let n = diff_keyed(ViewTree::new(&a), ViewTree::new(&b), &mut out);
    // **② 有 key ⇒ min(new.len, buf) = min(2, 8) = 2**
    assert_eq!(n, 2);
    // **且它不是 min(max(5,2),8) = 5**
    assert_ne!(n, 5);
}
```

**第二个测试里的 `assert_ne!(n, 5)` 是关键 ——**
**它直接把「两条路径不同」写成了一个断言。**

## 3 **变异证红**【实测】

```rust
// MUTANT: 用 diff 的口径
let nn = if old.len() > new.len() { old.len() } else { new.len() };
let cap = if out.len() < nn { out.len() } else { nn };
```

```
test tests::diff_keyed_with_keys_returns_min_of_new_len ... FAILED
assertion `left == right` failed
  left: 5
 right: 2
```

**精确捕获了「用错口径」这个错。**

## 4 读数

```
check: 49/49
aui-core: 103 passed（原 101）
全库宿主测试: 1238
变异证红: left 5 vs right 2
```

## 5 **诚实边界**

| 项 | 状态 |
|---|---|
| **`diff_keyed` 两条路径都验了** | ✅ **已实测** |
| **两个口径确实不同** | ✅ **已实测（`assert_ne!(n, 5)`）** |
| **变异证红** | ✅ **已实测** |
| **`check`** | ✅ 49/49 |
| **`removed_count` 已验吗** | ❌ **未验** |
| **它是 Aurora 真机读数吗** | ❌ **不是** |

## 6 **一个必须说清楚的事**

**ADR-641 写着「`diff_keyed` 未验」。本片验了 —— 而验出一个口径差异。**

| 假如没验 | 后果 |
|---|---|
| 以为两个函数口径相同 | **下一个人会把 `diff` 的公式套到 `diff_keyed` 上** |
| **验了并写成断言** | ✅ **那个错会被当场抵住** |

## 7 一个方法论

**「两个函数名字相似」不等于「它们口径相同」。**

| 函数 | 口径 |
|---|---|
| `diff` | `min(max(old,new), buf)` |
| **`diff_keyed`** | **`min(new, buf)`** |

**而「不同」本身就是一个需要被写下来的事实 ——**
**否则下一个人会用一个公式去推两个函数。**

## 8 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **验 `removed_count`** | 它与 `diff_keyed` 是一对，而它没测试 |
| 2 | **对账 `FrameStats.widgets_updated`** | 它也进判据 |
| 3 | 对照表剩下的两个 ❌（§4.9、§9） | 它们需内核或 host-ui |

## 9 未决

1. **`removed_count` 未验**。
2. **`FrameStats.widgets_updated` 未对账**。
3. **`ExecStats.pixels` 恒为 0**（ADR-639 未修）。
4. **三棵树进真用户程序未完成**（ADR-632）。
5. **§4.9 T0–T6 未开展**。
6. **§9.1/§9.2 迁移未开展**。
7. **`t_elf_load_run` / `t_heapprobe_heap` FAIL**（既有）。
8. **`link.ld` 不在 cargo 依赖图里**。
9. **Alt-Tab 仍未接**。
10. 真机 0/51。
