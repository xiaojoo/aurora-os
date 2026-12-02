# ADR-321：AuroraFS 写路径的第一片（命名空间校验 + 事务顺序）

状态：**已采纳（2026-12-02）**。关联：ADR-280/288/294/296/297（格式层与只读产品挂载）；BACKLOG §617。

## 1. 背景：只读是一个常量，不是能力缺失

`/aurora` 挂载点的写拒绝，根因是 `kernel/src/filesystem/fs_open.rs` 里这一行：

```rust
MountEntry { prefix: "/aurora", port: aurora::PORT, writable: false, backend: Aurora }
```

`open_node_product(path, OPEN_WRITE)` 先查 `m.writable`，为假就返回 `BadFlags`。
**后端根本不参与判断。**

而格式层其实已经齐了：`alloc`（COW 分配器）、`btree`（B+ 树与 COW 路径复制）、
`data`（数据头与校验和）、`namespace`（inode 编解码）、`snapshot`（快照表）、
`writeback`（写回队列）。`kernel/src/filesystem/aurorafs.rs` 也有
`publish_data_object_transaction` / `stage_data_object` 这些写入原语。

缺的是**把原语按正确顺序串成一次事务**，以及**命名空间层面的准入校验**。

## 2. 本片做了什么

新增 `crates/host-aurorafs/src/write.rs`：

### 2.1 事务顺序（`WRITE_STEPS`）

```text
AllocData → WriteData → AllocInode → WriteInode → AllocNode → WriteNode
→ FlushBeforePublish → PublishRoot → FlushAfterPublish
```

**`PublishRoot` 是唯一的原子点。** 前面任何一步失败，旧 root 仍然有效，读者看到的还是旧版本。
这就是 COW 的全部价值 —— 不是「更快」，是「失败时不用回滚」。

两处 flush 缺一不可：

- 发布**前**不 flush ⇒ 新数据没落盘就切了 root ⇒ 崩溃后 root 指向空洞；
- 发布**后**不 flush ⇒ root 本身没落盘 ⇒ 崩溃后回到旧版本（这个反而是安全的，但仍不该省）。

### 2.2 准入校验（`check_request`）

五条判据，**不碰盘**（`lookup` 是回调，宿主测试用内存表驱动）：

| 判据 | 拒绝码 |
|---|---|
| 父目录必须存在且是目录 | `NoParent` |
| 新建时名字不能已存在 | `AlreadyExists` |
| 覆盖时 `expect_inode` 必须等于现有 `data_lba` | `InodeMismatch` |
| 覆盖时目标必须存在 | `NotFound` |
| 数据不超过 `MAX_OBJECT_BYTES`（4096） | `TooLarge` |

**为什么用 `data_lba` 而不是「自增 inode 号」**：`InodeRecord` 本身**没有**独立 id，
它的身份就是它指向的数据块。多加一个字段就是改格式（需独立 ADR）。

## 3. 负样本（五条，全部精确变红且指名）

| 变异 | 红掉的测试 |
|---|---|
| M1 发布前不 flush（占位成 `AllocData`） | `write_steps_have_flush_before_publish_and_after` |
| M2 先发布再写数据（顺序反转） | 同上 |
| M3 覆盖时不比对 `data_lba` | `overwrite_with_wrong_inode_is_rejected` |
| M4 父目录不存在时当成根目录继续 | `create_under_missing_parent_is_rejected` |
| M5 不检查大小上限 | `oversized_object_is_rejected` |

### 3.1 两条变异第一版是**编译失败**，不是变红

首轮 M1（删掉 `Step::FlushBeforePublish`）与 M4（`let _ = lookup(parent)`）都 `rc=101` 但
**没有任何失败测试、没有 test result 行** —— 那是数组长度变了、变量未使用导致的编译错。

**编译失败不是变异证红。** 判据要的是「代码改了、测试跑了、指定那条红了」。
重写后：M1 用 `AllocData` 占位（保持 9 元素）、M4 改成 `is_some_and` 写法，两条才真正变红。

这条坑值得记：**变异脚本必须区分「编译失败」与「测试失败」**，否则会把编译错当成判据有效。

## 4. 读数

- `cargo test -p host-aurorafs write`：**20 passed**（`write::tests` 8 条 + 其他过滤命中）。
- 其中 `write_steps_have_flush_before_publish_and_after` 是**顺序判据**：
  它比对的是数组下标，一次就红 —— 而真实盘上顺序错了表现为「偶发读到旧数据」，
  要跑一万次才撞见。**把顺序提成可比较的数据，是这个模块存在的主要理由。**

## 5. 本片**没有**做的（重要）

- **没有把 `/aurora` 改成可写**。挂载点仍是 `writable: false`，产品路径仍拒绝写。
  改它要动 `MOUNTS` 表与 `aurorafs-rw` 特性，那是下一片。
- **没有真实执行写事务**。本片只做「顺序描述」与「准入校验」，
  `WRITE_STEPS` 还没有执行者 —— 它现在是一张**规格表**，不是一条跑得通的路径。
- 没有页缓存、没有并发挂载、没有多级目录创建、没有 truncate/rename/unlink。
- 没有跑 QEMU。本片全部是宿主测试。

## 6. 未决

1. `WRITE_STEPS` 的执行者：谁来按这张表调 `alloc`/`btree`/`data`/`namespace`？
   放 `kernel/src/filesystem/aurorafs.rs` 还是新模块？
2. `/aurora` 可写是否用独立特性 `aurorafs-rw`（避免改无关档的 `-C metadata`，见 ADR-298 的教训）。
3. 多级目录创建与 unlink 需要 B 树删除语义，格式层还没有。
4. 真实断电注入验证（当前只有建模）。
