# ADR-329：`/aurora` 改为可写（产品挂载点接通）

状态：**提议（2026-12-02）**。关联：ADR-328（写入跑通）、ADR-297（只读产品挂载）；BACKLOG §625。

> 挂载点已接通、写入能力已接，但**产品路径的「写后立刻打开」仍失败**。
> 内核级 ktest 全过（180/180），产品级那一条红。如实记录。

## 1. 做了什么

### 1.1 `MOUNTS` 加第 5 份表

```rust
#[cfg(feature = "aurorafs-rw")]
pub const MOUNTS: &[MountEntry] = &[
    MountEntry { prefix: "/aurora", port: aurorafs::PORT, writable: true, backend: MountBackend::Aurora },
    MountEntry { prefix: "/", port: PORT, writable: false, backend: MountBackend::Fat },
];
```

与 `aurorafs-ro` 互斥：同一份镜像不能既按只读挂载又按可写挂载 —— 那会让「写拒绝」那条判定失去意义。

### 1.2 放宽 62 处 `#[cfg(feature = "aurorafs-ro")]`

`aurorafs-rw` 要复用只读档的全部结构（`AuroraOpened`/`AuroraCursor`/`MountBackend::Aurora`/
`grant_aurora_file` 等），所以把 `fs_open.rs`（9 处）、`aurorafs.rs`（10 处）、
`sched/user.rs`（6 处）、`capability/handle.rs`（37 处）的门控改成 `any(aurorafs-ro, aurorafs-rw)`。

### 1.3 `fs_open` 的写分支

```rust
#[cfg(feature = "aurorafs-rw")]
if flags == OPEN_WRITE {
    match aurorafs::write_file(&disk, sub, b"aurora-write-probe") {
        WriteOutcome::Ok { .. } => {}
        _ => return Err(NodeError::Vfs(VfsError::Aurora)),
    }
}
```

**顺序不能反**：`open` 会去 B 树里查这条路径，文件还不存在就返回 `NotFound`。
所以先 `write_file` 建条目并发布新根，再走只读打开。

**本片只支持「打开即写」**：数据内容是内核固定的探针串，不是调用方给的。
真正的「用户态 write 连续落盘」需要文件游标与增量写，是另一片。

## 2. 读数

- **内核级 ktest：181 条，180 过 1 红** —— 红的正是新增的产品级那条。
- 写入能力本身：`data_lba=23 inode_lba=24 used=33→37 世代=9→10 写入=true 可读=true`（内核级那条）。
- `check` **28/28**。

## 3. 新发现的缺陷：写后立刻打开失败

```
fs-open: aurora 打开失败 sub=/PRODWR.TXT err=Aurora
aurorafs-prodwrite: 挂载可写=true 产品写=false 写后可读=false ⇒ false
```

**写本身成功了**（没有打印「写失败」），但紧接着的 `aurorafs::open` 返回 `Aurora`。

**未查明**。已排除：

- 挂载表 `writable`（日志确认 `true`）；
- `resolve` 的 `sub`（确认是 `/PRODWR.TXT`，带前导 `/`）；
- 世代不一致（`next.root_generation` 与 manifest 数据头的 `record.generation` 同源）。

**下一步**：在 `aurorafs::open` 内部逐层加日志（`read_transaction` → `Namespace::mount` → `lookup_at`），
看它倒在哪一层。最可能是 `Namespace::mount` 对 manifest 数据头的 `payload_sectors`/`payload_bytes` 检查。

## 4. 一条方法论：用例顺序依赖

第一版产品级 ktest 报了 `产品写=false`，但日志显示**另一次写**在它之后成功了。
原因是这条用例**依赖另一个用例先写过盘**（`.ktests` 的顺序由链接器决定）。

AGENTS.md 明确写着「用例必须自足」。第一版违反了这条 —— 补了注释，但**真正的修复还没做**
（它现在仍会在别的用例之后跑时通过、先跑时失败）。

## 5. 本片**没有**做的

- **产品路径的写后打开仍失败**（§3）；
- 用户态 `write` 连续落盘（当前只有「打开即写」）；
- 页缓存、并发挂载、多级目录创建、truncate/rename/unlink、B 树删除；
- 真实断电注入、真机。
