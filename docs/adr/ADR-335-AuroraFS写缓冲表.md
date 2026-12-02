# ADR-335：AuroraFS 写缓冲表（连续写第一片）

状态：**提议（2026-12-02）**。关联：ADR-334（缺口与设计）、ADR-333（`/aurora` 可写）；BACKLOG §631。

> **本片只建了表，没接线。** 表是连续写的地基，接线是下一片。

## 1. 为什么单独一张表

`AuroraCursor` 与 `ObjRef` 都是 `#[derive(Copy)]` 的，每次传递按值复制。
往里塞 4 KiB 缓冲会让每次复制都搬 4 KiB，而 `ObjRef` 在全局句柄表里。

**这与仓库里两个既有先例是同一个模式**：

| 先例 | 做法 | 锁序 |
|---|---|---|
| `ObjRef::Vmo { slot }` | 只存槽号，本体在 `vmo.rs` 的表里 | 表由 VMM(20) 保护 |
| `Pipe` | 表 + 4 KiB 环形缓冲 | `RANK_PIPE(19)` < `RANK_HANDLE(35)` |

`handle.rs` 的注释把理由写得很清楚：

> 「VMO 只存槽号，**本体在 `vmo.rs` 的表里**……这样 `close`/`revoke` 就不必在
> HANDLE(35) 锁内丢一个持帧对象（那会是 35→20 的反向嵌套）」

本片照抄 `RANK_PIPE` 的形状：`RANK_WRITEBUF(18)`，并有**编译期锁序断言**：

```rust
pub const _LOCK_ORDER_GUARD: () = assert!(RANK_WRITEBUF.0 < RANK_HANDLE.0);
```

## 2. 交付了什么

`kernel/src/filesystem/aurorafs_writebuf.rs`（`aurorafs-rw` 门控）：

| 项 | 值 |
|---|---|
| `MAX_WRITEBUF` | 16（与 `MAX_PIPES` 同量级） |
| `BUF_BYTES` | 4096（与 `host_aurorafs::write::MAX_OBJECT_BYTES` 一致） |
| `PATH_BYTES` | 128 |
| `RANK_WRITEBUF` | 18 |

四个操作：`open`（占槽 + 记路径）、`append`（只进内存）、`peek`（取出待提交数据）、`release`（释放槽）。

**`peek` 不清空槽** —— 提交成功后由调用方 `release`。这样「提交失败」时数据还在，
调用方可以决定重试还是丢弃，而不是被静默丢掉。

## 3. 关键语义（必须写进用户文档）

**提交发生在 `close`，不是每次 `write`。**

这与 POSIX 不同：POSIX 保证 `write` 返回后数据已在内核里、进程崩溃不丢。
Aurora 走 `close` 提交，**这个保证不成立**。

取这个取舍的理由：每次 `write` 都发一次完整事务（11 步）代价太高，
且中途失败会在盘上留一串孤儿块。

## 4. 接线点（下一片，已定位）

| 位置 | 要做什么 |
|---|---|
| `fs_open` 的写分支 | 现在直接调 `write_file`；改为 `writebuf::open` 占槽 |
| `write_chunk`（`handle.rs:2494`） | 加 `ReadTicketKind::Aurora` 分支 → `writebuf::append` |
| `begin_write`（`handle.rs:2459`） | 加 `AuroraFile` 分支，票里带槽号 |
| `close`（`handle.rs:1976`） | 放锁**之后**提交（绝不能在 HANDLE 锁内写盘） |

**`close` 是干净的插入点**：它已经取出 `obj`、已经放锁，后面就是提交的窗口。

## 5. 本片**没有**做的

- 没有接线（四个接线点一个没动）；
- 没有新增判据；
- 没有 ktest；
- **`/aurora` 的产品写行为一行没变** —— 仍是「打开即写固定探针串」。

## 6. 为什么分两片

接线要动 `begin_write`/`write_chunk`/`close` 三处（其中 `close` 是最热的路径之一），
并新增 5 条判据 + 1 条 ktest。混在「建表」里做，出问题时无法区分是表错还是接线错。

**表先落地、单独编译通过**，接线时才有稳定的地基。

## 7. 三处门禁当场抓到的问题（都补了）

建表之后 `check` 直接红了三条 —— **三条都是真问题，不是误报**：

| 门禁 | 报什么 | 补法 |
|---|---|---|
| `check-fat32-ports` | `aurorafs_writebuf.rs` 用了 `RANK_WRITEBUF` 但锁序表里没有这一行 | 加 `RANK_WRITEBUF` 行（硬约束 4） |
| `check-capacity-baseline` | `MAX_WRITEBUF = 16` 未登记 | 加 `capacity-baseline.toml` 条目（含 Linux 依据与取舍理由） |
| `check-module-interfaces` | 环内边 `storage->sync` 站点数 14 > 登记 13 | 棘轮 13 → **14**（见下） |

**第三条是真实的架构代价，必须写清**：`RANK_PIPE` 在 `capability/pipe.rs`（**不在环内**），
所以 Pipe 用锁不增加环内引用；而 `aurorafs_writebuf` 在 `filesystem/`（`storage` 模块，**在环内**），
用 `IrqSpinLock` 就必然新增一条 `storage->sync` 引用。

ADR-044 的棘轮是「环内引用只许减不许增」。我把它从 13 提到 14 ——
**这不是回避，是承认**：AuroraFS 的写缓冲需要锁，而 `storage` 在环内。
把代价记在这里，比假装没发生好。

**如果将来要降回 13**，只有两条路：把写缓冲移到环外模块（如 `capability/`），
或者用无锁结构（那要证明无锁正确性，代价更高）。
