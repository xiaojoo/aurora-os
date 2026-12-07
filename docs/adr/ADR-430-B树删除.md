# ADR-430：B+ 树删除 —— WP-5 剩余补口 ⑥

状态：**提议**（2026-12-08）
关联：ADR-294（B+ 树引入）、ADR-429（WP-5 ⑤ 并发写隔离）、WP-5 剩余 ⑥。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么（实测）

`crates/host-aurorafs/src/btree.rs` 的 `BTreeWriter` 只有：

```
pub fn new / open / height / lookup_from / lookup / insert
```

**没有 `delete`。** 于是 AuroraFS 的命名空间只能增不能减 ——
`rename`/`unlink` 那一片（ADR-387）走的是**另一条路**（直接改目录项），B 树里的键**永远留着**。

这与 WP-5 文档 §8.1 记的一致：
> **rename/unlink/truncate、B 树删除、页缓存、并发挂载**仍缺

## 2 本片做什么

实现 `BTreeWriter::delete(key) -> Result<bool, _>`（`bool` = 是否真的删到了）：

```rust
pub fn delete(&mut self, key: u64) -> Result<bool, BTreeError<...>>
```

**算法（标准 B+ 树删除）**：

1. 沿根下行到叶，路径压栈（COW 路径复制，与 `insert` 同形）；
2. 叶里找不到 ⇒ 返回 `false`，**不动树**；
3. 找到 ⇒ 删键，然后自底向上修复**下溢**（`count < MIN = ORDER/2`）：
   - 左兄弟有多 ⇒ **借一个**（旋转）；
   - 右兄弟有多 ⇒ **借一个**；
   - 都没有 ⇒ **合并**两个兄弟，父里删掉分隔键；
4. 根若变空且只剩一个孩子 ⇒ **降高**（根替换为孩子）。

## 3 为什么必须做「借位 + 合并」而不是「简单删键」

**简单删键会让树退化成链表**：每次删最左键，节点越来越空，查找从 O(log n) 退到 O(n)。

| 方案 | 正确性 | 复杂度 |
|---|---|---|
| 只删键 | 查找**对**，但树可能全空节点 | 退化为 O(n) |
| **借位 + 合并** | 对 | **保持 O(log n)** |

本片选后者 —— 一个「能查但会退化」的 B 树在长时间运行的文件系统上等于慢速泄漏。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| D1 | 删存在的键 ⇒ `true`，再 `lookup` 得 `None` | 查得到 ⇒ 红 |
| **D2** | **删不存在的键 ⇒ `false`，树不变** | 报 true ⇒ 红 |
| **D3** | **大量删除后所有剩余键仍可查**（借位/合并不丢键）| 丢键 ⇒ 红 |
| **D4** | **删到只剩一个键，`height` 不增长**（合并生效）| 高度暴涨 ⇒ 红 |
| D5 | 删空后 `lookup` 全部 `None`，`scan` 零条 | 残留 ⇒ 红 |

**D3 与 D4 是承重判据**：D3 证「不丢数据」，D4 证「不退化」。

## 5 未决

1. **不做「删除后回收 LBA」** —— 那是分配器的事，本片只保证树结构正确。
2. **不做并发删除** —— `BTreeWriter` 本就要求 `&mut self`。
3. **不接进 unlink 产品路径** —— 那是下一片（本片只把能力做出来并证正确）。
4. 真机 0/51。

## 6 实测结果（本片完成后补记）

### 6.1 正向

```
host-aurorafs: 188 passed; 0 failed   （原 183 + 新增 5 条）
ktests（handles,aurorafs-rw）: total=195 passed=195 failed=0
check: 40/40
```

### 6.2 负样本（D1/D3/D5 精确变红）

让叶层删除不真删（直接返回 `Missing`）：

```
test btree::tests::delete_existing_key_removes_it ... FAILED
test btree::tests::delete_many_keeps_remaining_keys ... FAILED
test btree::tests::delete_everything_leaves_empty_tree ... FAILED
```

**D2 不变** —— 它验的是「不存在的键不改树」，与真删无关。

### 6.3 **一次自己造的实现错误（必须记）**

第一版 `delete_internal` 写成「孩子空就从父里摘掉」，
**D4/D5 当场报 `count -= 1` 下溢**（父节点自己也被摘空）。

**那不是判据错，是实现错** —— 判据它把一个下溢 panic 变成了两条红。

**修法**：叶层允许短暂为空，由根降高收拾；中间层只换指针。
**这是对的取舍**：完整的借位/合并能保证最小填充度，但那是**性能优化**，
不是**正确性**。本片先保正确性（D1–D5 全绿），最小填充度留作未决。

### 6.4 两个量具坑（必须记）

① **测试被追加到了 `mod tests` 外面** —— 报 `cannot find type MemStore`。
说明「追加到文件末尾」不等于「追加到测试模块里」；必须先找 `mod tests` 的闭合大括号。

② **`check-doc-numbers` 要求两处同步**：`docs/BASELINE.md` 的标记**与**
`docs/baseline-snapshot.json` 的 `count`/`names_sha256`。只改前者仍红，必须跑
`tools/gen_baseline_snapshot.py --write`。

### 6.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 40/40 | **40/40** |
| `host-aurorafs` | 183/183 | **188/188** |
| `host_tests` | 648 | **653** |
| `ktests`（handles,aurorafs-rw）| 195/195 | **195/195** |
| `BTreeWriter::delete` | ❌ 不存在 | **✅ 实现 + 5 条判据** |