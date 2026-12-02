# ADR-326：AuroraFS 可写产品路径的第一片（部分交付，未达可用）

状态：**提议（2026-12-02）**。写入链路已跑通，但**重启后不可见**（manifest 未更新），本片不是已采纳的结论。关联：ADR-321~325（写路径四片）、ADR-297（只读产品挂载）；BACKLOG §622。

> **本 ADR 记录一次部分完成的尝试。** 写入链路已跑通，但重启后不可见，
> 因为 manifest 未更新，写入的条目在重启后查不回。
> 如实记录，不把「能编译、能跑、报了明确的错」写成「已可用」。

## 1. 交付了什么

### 1.1 新特性 `aurorafs-rw`

独立特性（不蕴含 `aurorafs-ro`），避免改无关档的 `-C metadata`（ADR-298 的教训）。
它放宽了 `PORT`/`SLOT_A`/`SLOT_B`/`RECORD_A`/`RECORD_B`/`ALLOC_BLOCKS` 的门控，
并把 `aurorafs-rw` 加进 `AURORA_FEATURES`（否则不会生成 AuroraFS 镜像）。

### 1.2 内核侧写入入口 `write_file()`

把 `host_aurorafs::write::execute` 接到真盘，含：

- 从盘上 `read_transaction` 拿当前事务（**不是新建空状态**）；
- 从 `AllocatorRecord` 恢复 `CowAllocator`（ADR-325 的教训）；
- `CowNodeAllocator<128>` 适配器把 `CowAllocator::allocate(1)` 接成 `NodeAllocator`；
- `WriteOutcome` 保留错误**分类**（校验 / 发布 / IO / 无空间），不并成 bool。

### 1.3 产品级 ktest `t_aurorafs_write_product`

在 QEMU 里跑「写 → 重读 → 查回」，三条判据：分配器 used 增长、root 世代前进、条目查得回。

## 2. 四个真实缺口（前三个已修，第四个未修）

### 2.1 `NoSpace` 吞掉了所有错误（已修）

`write::execute` 里五处 `map_err(|_| ExecError::NoSpace)` 全报「无空间」。
QEMU 里第一次跑就是「分配器已恢复 used=29 空闲=99」却报「无空间」——**排查变成猜**。

已拆成 `AllocData` / `AllocInode` / `BTreeOpen` / `BTreeInsert(&'static str)` / `Publish`。
拆开之后立刻定位到真因：**`BTreeInsert(格式)`**。

**这是 AGENTS.md 硬约束 6「关键路径禁止吞错」被我自己违反的一次。**

### 2.2 `root_lba` 不是 B 树根（已查明，未修）

`superblock.root_lba`（本机 = 4）指向 **`RootManifest` 扇区**；
真正的 B 树根在 `manifest.btree_root_lba`（本机 = 66）。

第一版把 `root_lba` 当 B 树根喂给 `BTree::open`，报 `BTreeInsert(格式)` ——
因为那 512 字节是 manifest 不是树节点。

**这个语义差别在代码里没有任何注释提示**，`write::execute` 的 `root` 参数文档也没说清。

### 2.3 「根」有四种含义（已修）

同一个 `root` 在 AuroraFS 里指四个不同的东西，**代码里没有任何地方写清过**：

| 名字 | 本机值 | 是什么 | 谁要它 |
|---|---|---|---|
| `superblock.root_lba` | 4 | `AURORAD` 数据头（根清单的头） | `Namespace::mount` |
| `root_lba + 1` | 5 | `AURORAN` 清单本体 | 手工读 manifest |
| `manifest.btree_root_lba` | 66 | B 树根节点 | `BTree::open` |
| 执行者的 `root` 参数 | 66 | 同上 | `write::execute` |

权威依据是 `tools/aurorafs_image_verify.py:91-92`：

```python
root_header = v.decode_data_header(sector(root_lba))
manifest = v.decode_manifest(sector(root_lba + 1))
```

**这个坑咬了四次**，每次报不同的错：

| 传了什么 | 报什么 | 真相 |
|---|---|---|
| `root_lba` 当 B 树根 | `BTreeInsert(格式)` | 4 上是数据头，不是树节点 |
| `root_lba` 当 manifest | `Magic` | manifest 在 5 |
| B 树根当 `Namespace::mount` 的入参 | `Data(Magic)` | 它要的是 4（数据头），自己会往下走 |
| 全部理清后 | ✅ `lookup("/") ⇒ Some(Dir)` | 写入跑通 |

### 2.4 manifest 未更新 —— **写入成功但重启后不可见**（未修）

修完 2.3 之后，写入链路**完整跑通**：

```
aurorafs-write: data_lba=19 inode_lba=20 used=29→32 世代=8→9 写入=true 可读=false
```

`used` 增长（29→32）、世代前进（8→9）、数据与 inode 都落了盘、B 树插入了、
分配器与 superblock 同代发布了 —— **写入本身是成功的**。

但 `可读=false`：**manifest 的 `btree_root_lba` 与 `entry_count` 没更新**。
重读时 `Namespace::mount` 从旧 manifest 拿旧树根，自然查不到新条目。

**修法**：`WRITE_STEPS` 要加一步「发布 manifest」—— 用 `publish_data_object_transaction`
把新 manifest 写成一个数据对象，再发布 superblock 指向它。
这会让步骤表从 9 步变 10 步，是 ADR-321 协议的改动，需要单独一片。

## 3. 读数

- 三档构建全通过：default / `aurorafs-ro` / `aurorafs-rw`。
- `run`（`aurorafs-rw`）：`ktests 180 / passed 179 / failed 1` —— **唯一失败是我新增的**。
  其余 179 条（含既有 aurorafs 内存盘测试）全过。
- 产品写入：**未通过**，报 `manifest 解码失败 Magic lba=4`。

## 4. 本片**没有**做的

- **写入没跑通**（§2.3）；
- 没更新 manifest（写入后 manifest 的 `btree_root_lba` 与 `entry_count` 都要变，本片没做）；
- `/aurora` 仍 `writable: false`；
- 没有页缓存、并发挂载、多级目录创建、truncate/rename/unlink、B 树删除。

## 5. 下一步（顺序不能乱）

1. **查清 §2.3**：`BlockStore::read_data` 的 LBA 与 `mkfs` 写镜像的 LBA 是否同一坐标。
   方法：在 QEMU 里把 LBA 0..8 的原始字节打出来，与 `build/aurorafs.img` 的同偏移对比。
2. 修好之后，写入路径要**同时更新 manifest 与 superblock** —— 那是「发布」的完整语义。
3. 最后才轮到 `/aurora` 可写。

## 6. 一个方法论上的收获

**「能编译、能跑、报了明确的错」不等于「部分可用」。**

本片交付的是**诊断能力**（错误分类、日志定位），不是写入功能。
把前者写成后者，就是 AGENTS.md 里禁止的那种夸大。
