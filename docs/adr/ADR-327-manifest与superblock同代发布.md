# ADR-327：manifest 与 superblock 同代发布（AuroraFS 写路径第五片）

状态：**提议（2026-12-02）**。关联：ADR-326（发现的缺口）、ADR-289（数据对象事务）；BACKLOG §623。

> **宿主侧全部通过（143 条），QEMU 里仍差最后一步。** 如实记录。

## 1. ADR-326 留下的最后一个缺口

ADR-326 让写入链路跑通了，但 `可读=false`：**manifest 的 `btree_root_lba` 与 `entry_count` 没更新**。
`Namespace::mount` 从旧 manifest 拿旧树根，查不到新条目。

## 2. 本片做了什么

### 2.1 `WRITE_STEPS` 从 9 步扩到 11 步

```text
AllocData → WriteData → AllocInode → WriteInode → AllocNode → WriteNode
→ AllocManifest → WriteManifest → FlushBeforePublish → PublishRoot → FlushAfterPublish
```

中间两步是新的。**manifest 也要 COW**：新清单写到新块，旧清单原样留着，
superblock 一换就整代切换 —— 读者看到的是「旧 manifest + 旧树」或「新 manifest + 新树」，
不会看到「新 manifest + 旧树」这种半成品。

### 2.2 `superblock.root_lba` 指向 manifest，不是 B 树根

```rust
root_lba: manifest_lba,   // ← 不是 *root（B 树根）
```

这是 ADR-326 §2.3「根有四种含义」的第五次落地。`Namespace::mount` 把 `root_lba` 当 `AURORAD` 数据头，
自己往下读 `root_lba+1`（清单）与 `manifest.btree_root_lba`（树）。

### 2.3 用 `publish_data_object_transaction` 而不是 `publish_transaction`

后者要求 `next.root_lba` 是**已存在**的根；而这里新根是一份**刚写的数据对象**。
前者会先 `stage_data_object` 校验「数据头与本代匹配」，再提交事务 ——
那正是「manifest 与 superblock 同代」的机器保证。

## 3. 读数

### 3.1 宿主侧：143 全过

关键一条 `publish_makes_the_write_visible_after_a_restart` 改成走**真实的重启路径**：

```rust
let ns = Namespace::mount(&disk, reread.superblock.root_lba, reread.superblock.root_generation)?;
let (lba, _) = ns.lookup_at(b"/a/x")?.expect("重启后必须查得到");
```

**第一版用 `BTreeReader::open(disk, root_lba)` 直连树根 —— 那绕过了 manifest，**
测不出「manifest 有没有发布」。改完才真的验到点上。

### 3.2 QEMU：仍差最后一步

```
aurorafs-write: 发布失败（publish_transaction 拒绝）
```

`publish_data_object_transaction` 内部会调 `publish_transaction`，而后者经 `transaction_target` 查七件事。
QEMU 里 `record` 来自 `CowNodeAllocator::record()`（`CowAllocator` 的快照），
其中 `record.slot` 与 `transaction_target` 要求的 `target`（当前槽的对面）**很可能不一致**。

**已实测**（QEMU 日志）：

```
txn.root.slot=B  txn.allocator.slot=B  txn.allocator_slot=B
rec.slot=B  rec.gen=8  alloc.gen=8  root_gen=8
```

`transaction_target` 要求 `record.generation > current.allocator.generation`，
而两者都是 **8** —— **世代没前进**。

`CowAllocator::record()` 返回 `state(self.active)`。`restore_record` 把 `generation=8` 写进 `state(B)` 并令 `active=B`。
之后每次 `allocate` 会写 `state(对面)` 并把 `active` 切过去，世代自增。
所以若分配真的发生了，`record()` 应给出 `gen ≥ 9`。

**它给了 8 ⇒ 说明本次写入的所有 `allocate` 都没有推进 `CowAllocator` 的世代。**
最可能的原因：`CowNodeAllocator::allocate` 调 `inner.allocate(1)` 失败后被吞成 `Err(())`，
而执行者把它映射成 `AllocManifest`/`AllocData` —— 但日志里没有分配失败。
另一可能：`record()` 读的是 `state(active)` 而 `allocate` 写的是 `state(target)` 后切 `active`，
两者在**同一代**上，世代字段未必前进。**这一点未验证。**

## 4. 本片**没有**做的

- **QEMU 里写入仍未通过**（§3.2）；
- `/aurora` 仍 `writable: false`；
- 页缓存、并发挂载、多级目录创建、truncate/rename/unlink、B 树删除。

## 5. 下一步

查 `CowAllocator` 的 `active` 槽与 `transaction_target` 的 `target` 之间的关系。
方法是：在 QEMU 里把 `record.slot`、`txn.root.slot`、`txn.allocator.slot` 三个值打出来，
与 `transaction_target` 的三条检查逐条对。

## 6. 一条方法论

**宿主测试全过不代表产品路径能跑。** 本片宿主侧 143 条全绿，QEMU 里仍失败 ——
两者的差别是**盘上状态的真实形状**（镜像里的槽位、世代、位图），而宿主测试用的是 `MemDisk` 的合成状态。
这类差别只有真跑才暴露。
