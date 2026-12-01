# ADR-293：AuroraFS 有界快照保留表

状态：**已采纳（2026-11-29，S6 快照保留首片）**。关联：ADR-282/286。本 ADR 只固定内存中的显式快照保留，不把快照表写入磁盘，也不实现快照树、自动回收或产品挂载。

## 1. 表模型

- `SnapshotTable<const N>` 固定 N 个槽；每槽保存非零快照 id、完整 `AllocatorRecord` 与引用计数。
- `capture(id, allocator)` 复制当前分配器记录并令 refs=1；id 必须唯一，表满返回 `Full`。
- `pin(id)` 增加引用，`unpin(id)` 减少引用；refs 为 0 时仍保留记录，但禁止恢复。
- `release(id)` 只删除 refs=0 的槽；`restore(id, allocator)` 只接受 refs>0 的存活快照，并复用 ADR-286 的记录校验。
- 不提供隐式 eviction、id 复用或自动回收；调用方必须显式释放。

## 2. 与双缓冲分配器的关系

- 双缓冲槽只保证两代物理状态；快照表保存完整位图快照，因此第三、第四代事务覆盖物理槽后，旧快照仍可显式恢复。
- 恢复旧快照等于把保存的记录写回指定 metadata 槽并设为活动槽；后续事务从该代继续递增。
- 快照表不改变 `CowAllocator` 的两代快照指针语义，也不宣称磁盘持久化。

## 3. 验证与边界

- 宿主测试覆盖四代捕获/恢复、pin/unpin、release、重复 id、表满、未知 id、refs=0 拒绝恢复。
- 变异必须证明：允许重复 id、忽略 refs=0、恢复错误 id、表满仍覆盖会使相应测试变红。
- 内核 ktest 在内存中跨四代事务恢复最早快照，并核对 used/generation/slot。
- 尚未实现快照持久化、引用计数跨进程共享、快照树、自动回收、B-tree、产品挂载或真实断电。

## 4. 实现读数（2026-11-29）

- `host-aurorafs` **75/75**，六包宿主 **415/415**，无 ignored；default 与 fs-rw 内核构建通过。
- 四种变异逐一证红：允许重复 id、忽略 refs=0、恢复错误 id、表满仍覆盖；还原后 75/75。
- QEMU `run-418` **96/96 PASS**，捕获/四代恢复/引用与容量三格全真；`fault-aurorafs-store-skip-flush` 的 `run-419` 仍精确红在既有 flush 相关格，快照格保持真。
- 证据 `build/s6-snapshot-host.log`、`build/s6-snapshot-mutations.log`、`build/s6-snapshot-six-host.log`、`build/run-418.log`、`build/run-419.log`。快照持久化、产品挂载与真实断电仍未验证。
- AOCI MCP 仍不可用，索引未更新；原因是服务断开/移除。
