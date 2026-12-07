# ADR-402：WP-5 ⑥ 收口 —— `rename` 与 `truncate` 的完整事务

状态：**已采纳**（2026-12-07；`host-aurorafs` **183/183**、`check 36/36`；两处负样本精确变红）
关联：ADR-387（三个判定函数）、ADR-389（`execute_unlink` 的 4 步事务）；
`crates/host-aurorafs/src/write.rs`。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-387 交付的是**三个判定函数**（回答「该不该允许」），**不改盘**。
ADR-389 补了 `unlink` 的完整事务。**`rename` 与 `truncate` 至今只有判定函数。**

## 2 两个 4 步事务

| 事务 | 步 |
|---|---|
| `execute_rename` | `OpenTree` → `InsertNew`（含改 inode path）→ `InsertTombSrc` → `AllocManifest`+`Publish` |
| `execute_truncate` | 前置拒扩展 → `OpenTree` → `InsertInode` → `AllocManifest`+`Publish` |

**为什么不合并成一个「namespace 事务」**：两者前置校验、影响面、失败处置都不同。
合并会让每一步都判「这次是哪种」——那正是 ADR-389 §2 拒绝过的形状。

**`rename` 为什么是两次 insert**：目标要新增键、源要改墓碑。
两次插入必须在**同一代**里发布，否则中间态可观察（源已删、目标还没建 ⇒ 文件消失）。

## 3 **一个实测抓出来的真实缺陷：rename 必须同时改 inode 的 path**

第一版 rename 只改树键，判据 R1 当场红：

```text
lookup dst: HashMismatch
```

**根因**：`Namespace::checked_inode`（`namespace.rs:307`）会校验
`inode.path()` 的 hash 是否等于树键，并校验 `inode.path()` 是否等于调用方给的路径。
只改树键、不改 inode 里的 `path` 字段，读回来必然 `HashMismatch`。

**修法**：`InsertNew` 那一步先读原 inode、把 `path`/`path_len` 改成目标路径、写回，再插树键。

**这一条不在 ADR-387 的判定函数里**，也不在 ADR-389 的 unlink 经验里 ——
unlink 不需要改 path（墓碑不看 path），而 rename 必须。**只有真的跑一遍才看得见。**

## 4 判据（能红）

| # | 判据 |
|---|---|
| R1 | rename 后新路径可查、旧路径查不到（**从盘上重新挂载验**）|
| R2 | rename **只做 4 步** |
| R3 | rename 到已存在目标 ⇒ `rename_target_ok` 拒绝（承重层是判定函数）|
| R4 | 源 == 目标 ⇒ `BadPath` |
| **R5** | **原 inode LBA 不变**（rename 不搬数据）|
| T1 | truncate 后 `Namespace` 读到的 size 变成新值 |
| T2 | truncate **只做 4 步** |
| T3 | truncate 到更大长度 ⇒ `TooLarge` |
| 额外 | truncate 到不存在路径 ⇒ `NotFound` |

## 5 负样本（两处精确变红）

| 变异 | 读数 |
|---|---|
| `rename` 返回 `src_inode + 1`（模拟搬了 inode）| **R5 红**：`rename 不许重新分配 inode` |
| `truncate` 去掉扩展检查 | **T3 红** |

## 6 一处判据自纠

第一版 R2 断言 4 步，实测读到 **5** —— 因为我把 `AllocManifest` 与 `Publish` 分开计数了。

ADR-402 的步骤表把这两步记成同一件事（④「换一代」），所以**合并计数才是对的**；
分开数会让「4 步」这个判据失去意义（它本来要证的是「不走 11 步的写数据流程」）。

**这是判据与文档不一致，不是实现错**。改的是实现里的计数点，不是把判据放宽到 5。

## 7 读数

| 项 | 前 | 后 |
|---|---|---|
| `host-aurorafs` | 177/177 | **183/183** |
| `host_tests` | 625 | **631** |
| `check` | 36/36 | **36/36** |

## 8 未决

1. **空间不回收**（ADR-387 §6 未决 1 继续开着）：truncate 只改 size，块不还。
2. **rename 不处理跨目录的父目录 inode 变更**（本仓库命名空间是扁平 hash，无父目录概念）。
3. **内核产品路径未接**：`fs_open` 只调 `write_file`，没有 rename/truncate 号。
4. **真机 0/51**。
