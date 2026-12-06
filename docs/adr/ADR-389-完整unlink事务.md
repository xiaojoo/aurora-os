# ADR-389：WP-5 ⑥ 后半 —— 完整 unlink 事务（把墓碑真的写进树）

状态：**提议**（2026-12-07）
关联：ADR-387（⑥ 前半，判定函数）；本文补它的「完整事务」尾巴。

> 写作纪律：每条结论标【实测】。

## 1 ADR-387 留下的尾巴

ADR-387 交付的是三个**判定函数**（`unlink_check` / `rename_target_ok` / `truncate_check`），
它们回答「该不该允许」，但**没有真的改盘**。

【实测】`unlink` 要真做，需要一次完整写事务：`BTree::open` → `insert(key, TOMBSTONE)` → 换 root → 发布。
而 `execute` 的 `WRITE_STEPS` 是**为写数据设计的**（11 步，含 `AllocData`/`WriteData`/`WriteInode`），
unlink **不需要数据块、不需要 inode** —— 塞进同一张步骤表会让每一步都要判「这次是不是 unlink」。

## 2 决策：独立的 `execute_unlink`

不硬塞进 `WRITE_STEPS`，而是写一个**专用事务**，只有 4 步：

```text
① OpenTree    —— 打开现有树（root == 0 ⇒ 空树，直接报 NotFound）
② InsertTomb  —— insert(path_hash, TOMBSTONE)
③ AllocManifest / WriteManifest —— 与写数据同形（manifest 必须与 root 同代）
④ PublishRoot —— 复用既有发布（含两道 flush）

**为什么复用发布路径而不是另写一套**：发布是「换 root + flush」的那套协议（ADR-281/287），
另写一套等于把「同代配对」那条不变量复制一遍，而复制的不变量迟早会分叉。

## 3 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| D1 | unlink 后 `Namespace::lookup` 返回 `None` | 墓碑没写进树 ⇒ 红 |
| D2 | unlink 后 **scan 不出现该项**，但 `entry_count` **不变** | 计数变了 ⇒ 红 |
| D3 | unlink 不存在的路径 ⇒ `NotFound`（不静默成功） | 静默成功 ⇒ 红 |
| D4 | unlink 不分配数据块（`AllocData` 步数 == 0） | 分配了 ⇒ 浪费 ⇒ 红 |
| D5 | 同一路径二次 unlink ⇒ `NotFound` | 二次成功 ⇒ 红 |

**D4 是「不搬数据」的直接证据**：unlink 只改一个键值，不该产生数据块。

## 4 未决

1. **`rename` 与 `truncate` 的完整事务没做** —— 本片只做 unlink。
   `rename` 要改两个键（旧名墓碑 + 新名指向同 inode），`truncate` 要重写数据链，各自独立。
2. **空间不回收**（ADR-387 §6 未决 1 继续开着）。
3. **内核产品路径没接**。
4. 真机 0/51。
