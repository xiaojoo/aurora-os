# ADR-643：**`removed_count` 的无 key 路径从未被测过**

状态：**已采纳**（2026-12-09；`check 49/49`、**变异证红**）
关联：**ADR-642（`diff_keyed` 口径）**、ADR-580（`removed_count`）。

> 写作纪律：每条结论标【实测】。

## 1 **ADR-642 那句「它没测试」是错的**【实测】

**ADR-642 §8 写着：「验 `removed_count`」、「它与 `diff_keyed` 是一对，而它没测试」。**

**实测：它有两个测试。**

```
crates/aui-core/src/lib.rs:2449  fn removed_count_counts_deleted()
crates/aui-core/src/lib.rs:2457  fn nothing_removed_counts_zero()
```

**这是本会话第四次「以为没做，其实已经做了」。**

## 2 **但它们只覆盖了一半**【实测】

```rust
pub fn removed_count(old: ViewTree, new: ViewTree) -> usize {
    // …
    if o.key == 0 {
        // **无 key 的节点：只能按位置判**
        if new.node(i).is_none() { gone += 1; }
    } else {
        // **有 key：去新树里找**
        // …
    }
}
```

| 路径 | 已有测试 |
|---|---|
| **有 key（去新树找）** | ✅ **`removed_count_counts_deleted` / `nothing_removed_counts_zero`** |
| **无 key（按位置判）** | ❌ **一个都没有** |

**而两个现有测试用的都是 `nk(...)`（带 key）。**

## 3 两个新测试

```rust
// 两个都无 key（key: 0），新树只有 1 个 ⇒ 后两个都没了位置
let a = [… key: 0 …; 3];
let b = [… key: 0 …; 1];
assert_eq!(removed_count(ViewTree::new(&a), ViewTree::new(&b)), 2);
```

```rust
// 混合：位置 0 仍存在（无 key 那个不算删）；位置 1 的 key=7 不在新树
let a = [… key: 0 …, … key: 7 …];
let b = [… key: 0 …, … key: 8 …];
assert_eq!(removed_count(ViewTree::new(&a), ViewTree::new(&b)), 1);
```

**第二个测试盖的是「两条路径同时在同一棵树里」——**
**那是最容易写错的情形。**

## 4 **变异证红**【实测】

```rust
// MUTANT: 无 key 分支永不成立
if false {   // MUTANT
```

```
test tests::removed_count_counts_positional_removal_when_no_keys ... FAILED
assertion `left == right` failed
  left: 0
 right: 2
```

**精确捕获了无 key 路径的缺陷。**

## 5 读数

```
check: 49/49
aui-core: 105 passed（原 103）
全库宿主测试: 1240
变异证红: left 0 vs right 2
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **ADR-642 那句「没测试」是错的** | ✅ **已纠正** |
| **无 key 路径已补测试** | ✅ **已实测** |
| **混合路径也测了** | ✅ **已实测** |
| **变异证红** | ✅ **已实测** |
| **`check`** | ✅ 49/49 |
| **它是 Aurora 真机读数吗** | ❌ **不是** |

## 7 **一个必须说清楚的事**

**本会话已经四次「以为没做，其实已经做了」：**

| 次 | 我以为 | 实际 |
|---|---|---|
| ADR-418 | `cc.snd_una` 没同步 | 构造时同步的 |
| ADR-439 | 套接字激活没实现 | ADR-405 已完整实现 |
| ADR-445 | WP-6 L1 没做 | ADR-407 已完整实现 |
| **ADR-643** | **`removed_count` 没测试** | **有两个** |

**AGENTS.md 写着「下判断「X 没实现」之前，先搜三个地方」。**
**本片又踩了一次 —— 而这一次是在写 ADR 时写的断言，不是代码。**

## 8 一个方法论

**「没测试」这个断言很容易写，而它很难验。**

| 断言 | 怎么验 |
|---|---|
| 「它有测试」 | **grep 一下就行** |
| **「它没测试」** | **需要 grep 并确认零命中** |

**而第二种断言在没验时与第一种看起来一样 —— 它们都是一句话。**

## 9 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **对账 `FrameStats.widgets_updated`** | 它也进判据 |
| 2 | **先 grep 再写「未测试」这种断言** | 已四次踩坑 |
| 3 | 对照表剩下的两个 ❌（§4.9、§9） | 它们需内核或 host-ui |

## 10 未决

1. **`FrameStats.widgets_updated` 未对账**。
2. **`ExecStats.pixels` 恒为 0**（ADR-639 未修）。
3. **三棵树进真用户程序未完成**（ADR-632）。
4. **§4.9 T0–T6 未开展**。
5. **§9.1/§9.2 迁移未开展**。
6. **`t_elf_load_run` / `t_heapprobe_heap` FAIL**（既有）。
7. **`link.ld` 不在 cargo 依赖图里**。
8. **`wrap` 与 `for_each_line` 仍两套**（ADR-522/604）。
9. **Alt-Tab 仍未接**。
10. 真机 0/51。
