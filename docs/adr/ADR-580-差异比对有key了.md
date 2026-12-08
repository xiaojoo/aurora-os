# ADR-580：**差异比对有 key 了** —— 顶部插一项不再全量重绘

状态：**已采纳**（2026-12-09；`check 46/46`、**7 个新测试 + 变异证红**）
关联：ADR-579（差异比对）、§7.3（三棵树）。

> 写作纪律：每条结论标【实测】。

## 1 ADR-579 留下的问题

**按位置的差异比对在列表上会退化。**

```text
旧: [A B C]
新: [X A B C]      // 顶部插一项
```

| 算法 | 报什么 |
|---|---|
| `diff`（按位置）| **Replaced Replaced Replaced Added** —— 四个都变 |
| **`diff_keyed`** | **Added Same Same Same** —— 只新增一个 |

## 2 两个新函数

```rust
pub fn diff_keyed(old: ViewTree, new: ViewTree, out: &mut [Diff]) -> usize
pub fn removed_count(old: ViewTree, new: ViewTree) -> usize
```

### 2.1 **为什么要 `removed_count`**

**`diff_keyed` 的输出下标对齐新树**，所以被删除的旧节点**在 `out` 里没有位置**。

**它们必须单独数。**

## 3 **没有 key 时退化**

**不能因为加了 key 就破坏旧行为。**

```rust
if !any_key {
    return diff(old, new, out);   // 退化到按位置
}
```

**实测：全无 key 时 `diff_keyed` 与 `diff` 输出完全一致。**

## 4 **两个局限，都是有意的**

| 局限 | 为什么接受 |
|---|---|
| **O(n²)** | UI 列表常在数十到数百项，足够；**它不是通用差异算法** |
| **不处理移位** | key 从位置 5 挪到 0 会报 `Removed`+`Added`（不是 `Moved`）|

**第二条是有意的**：移位在 UI 上通常等于重建，
**而且少一种 `Diff` 变体就少一处要处理。**

## 5 **七个新测试**【实测】

| 测试 | 它咬什么 |
|---|---|
| **`insert_at_top_only_adds_one`** | **插一项却报全部变化** |
| **`position_diff_misreports_the_same_case`** | **证明 key 真的有用** |
| **`no_keys_falls_back_to_position`** | **加 key 破坏了旧行为** |
| `same_key_content_change_is_changed` | 同 key 内容变了没报 |
| `same_key_kind_change_is_replaced` | 同 key 类型变了降级 |
| **`removed_count_counts_deleted`** | **删一项没数到** |
| `nothing_removed_counts_zero` | 没删却报删了 |

```
test result: ok. 58 passed; 0 failed
（原 51）
```

## 6 **变异证红**【实测】

变异：永远退化到位置比对（`if !any_key` → `if true`）。

```
test tests::insert_at_top_only_adds_one ... FAILED
assertion `left == right` failed: 顶部新项应是 Added
  left: Changed
 right: Added
```

还原后 58 个全部通过。

## 7 读数

```
check: 46/46
aui-core: 58 passed（原 51）
全库宿主测试: 1101（原 1094）
```

## 8 **诚实边界**

| 项 | 状态 |
|---|---|
| **key 已支持** | ✅ **已实测** |
| **顶部插一项只报一个 Added** | ✅ **已实测** |
| **无 key 时退化不破坏旧行为** | ✅ **已实测** |
| **变异会红** | ✅ **已实测** |
| **`check`** | ✅ 46/46 |
| **O(n²)** | ⚠ **已知局限** —— 对 UI 列表足够 |
| **不处理移位** | ⚠ **有意的** —— 移位当重建 |
| **子树内部结构比对** | ❌ **仍未做** |
| **差异结果没有消费方** | ❌ **仍未接** |
| **第二/第三棵树** | ❌ **仍未做** |

**key 解决了「插一项全量重绘」；但差异结果仍然没有人用。**

## 9 两片的完整链

| 片 | 交付 | 留下的问题 |
|---|---|---|
| ADR-579 | View 树 + 按位置差异 | **插一项全量重绘** |
| **ADR-580** | **key + 按 key 对齐** | **没有消费方** |

**下一个问题很清楚：差异算了，但没人用它少重绘。**

## 10 未决

1. **差异结果没有消费方** —— 只有计算。
2. **子树内部结构比对未做**。
3. **第二棵树（Widget）未做**。
4. **第三棵树（Render Object）未做**。
5. **不处理移位** —— 有意的取舍。
6. **无障碍树仍不存在**。
7. **中键行为未实现**。
8. **Alt-Tab 仍未接** —— 修饰键位仍不在 16 字节里。
9. 两套换行实现仍未合并（ADR-522）。
10. 真机 0/51。
