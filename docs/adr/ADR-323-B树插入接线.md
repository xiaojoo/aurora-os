# ADR-323：把 B 树插入接进执行者（AuroraFS 写入变为可见）

状态：**已采纳（2026-12-02）**。关联：ADR-321/322（顺序表与执行者）、ADR-294（B+ 树）；BACKLOG §619。

## 1. ADR-322 留下的洞：写得进去，但查不到

ADR-322 的执行者走完了 `WRITE_STEPS`，但 `AllocNode` / `WriteNode` 两步是**空的**。
后果：数据与 inode 都在盘上，命名空间里**没有 `path_hash → inode_lba` 的映射** ——
写进去的条目**查不到**。

## 2. 先查清楚：B 树插入到底有没有

ADR-321/322 我写的是「B 树插入没做」。核实后发现**这句话不准确**：

`crates/host-aurorafs/src/btree.rs` 里 `BTree::insert` / `insert_at` / `insert_leaf` /
`insert_internal` / `write_new` **全都已实现**，且 `write_new` 每次 `allocate()` 新块 ——
**那就是 COW 路径复制**。已有 6 条测试，含 300 key 的分裂。

**真正的缺口是「执行者没调用它」，不是「B 树没有插入」。**
这与 ADR-318 那次（virtio 多扇区早已交付）是同一类错：读文档得出的缺口，实际在代码里已经存在。

## 3. 本片做了什么

### 3.1 给 `BTree` 加 `open`

原来只有 `new`（分配并写一个空叶根）。第二次写入必须接上**已有**的树，
没有 `open` 就只能每次建新树 —— 那会让第一条被第二条覆盖。

### 3.2 执行者改泛型

`BTree` 要 `&S: BlockData` 具体类型，接不了 `dyn BlockStore`。所以执行者签名改成：

```rust
pub fn execute<S: DataStore, A: NodeAllocator>(
    store: &S, allocator: &mut A, root: &mut u64, req, lookup, generation
) -> Result<Executed, ExecError<S::Error>>
```

ADR-322 的 `WriteTarget` / `BlockStore` 两个 trait **被删掉了** —— 它们是为了绕开
`dyn Store<Error = E>` 写不出来（`E0437`）而加的薄包装，改成泛型后不再需要。

### 3.3 `WriteNode` 真的插入

```rust
let key = path_hash(req.path)?;
let mut bt = if root_lba == 0 { BTree::new(store, allocator)? } else { BTree::open(store, allocator, root_lba)? };
bt.insert(key, inode_lba)?;
*root = bt.root();
```

## 4. 读数与一条**自己变红的旧断言**

`execute_walks_every_step_and_writes_data_before_inode` 原来断言「写 3 次」。
接上 B 树后它红了，实际是 **5 次**：

| 次 | 写什么 | 来源 |
|---|---|---|
| 1 | 数据头 | `WriteData` |
| 2 | 载荷 | `WriteData` |
| 3 | inode | `WriteInode` |
| 4 | B 树空叶根 | `BTree::new` |
| 5 | **COW 复制的叶节点** | `BTree::insert` |

**第 5 次写就是 COW 的直接证据**：插入没有原地改旧叶节点，而是新开了一块。
旧根仍指向旧叶，读者看到的还是旧内容 —— 这正是「失败时不用回滚」的来路。

我把这条断言从 3 改到 5，并在注释里写清每一步的来路。**改断言不是迁就代码，是记录一个新事实。**

## 5. 负样本（三条，全部精确变红）

| 变异 | 红掉的测试 |
|---|---|
| M9 插入 key 用错（拿 `inode_lba` 当 key） | `written_entry_is_visible_through_the_tree` + `second_write_appends_to_the_same_tree` |
| M10 每次都建新树（不接已有根） | `second_write_appends_to_the_same_tree` |
| M11 插入后不更新 root | 两条都红 |

### 5.1 我的变异脚本量具又错了一次

三条变异我记录成 `compiled: false`，但它们的 `test result` 行明明在 —— **它们编译了、跑了、红了**。

原因：检测器写的是 `'error:' not in txt`，而 **cargo 在测试失败时也打印**
`error: test failed, to rerun pass ...`。于是「测试红了」被误判成「编译失败」。

**这是本仓库第三次撞到「量具自己错」**（前两次：ADR-312 的 `split("|")` 不认转义、
ADR-321 §3.1 的编译失败与测试失败混淆）。判据应当是「有 `test result` 行」而不是「没有 `error:`」。

## 6. 两条核心判据

- `written_entry_is_visible_through_the_tree`：写进去的条目**必须能被独立 reader 查回来**，
  且指向同一个 inode；同时**没写过的路径必须查不到**（否则「查得到」是假的）。
- `second_write_appends_to_the_same_tree`：第二次写入必须接上已有的树，第一条不能丢。

## 7. 本片**没有**做的

- **`PublishRoot` 仍未实现** —— 执行者走到那步什么都不做。所以新根只在内存里，没落盘；
- **`/aurora` 仍 `writable: false`**；
- 没有页缓存、并发挂载、多级目录创建、truncate/rename/unlink；
- **没有跑 QEMU**，全部宿主测试。

## 8. 未决

1. `PublishRoot`：把新根写进 manifest + 选 root 槽 + flush，这是让写入**跨重启可见**的最后一步。
2. `/aurora` 可写是否用独立特性 `aurorafs-rw`。
3. B 树删除（unlink 需要）格式层还没有。
