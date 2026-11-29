# ADR-294：AuroraFS B+树节点格式与 COW 插入

状态：**已采纳（2026-11-30，S6 根索引首片）**。关联：ADR-280/287/289。本 ADR 只固定 512 字节 B+ 树节点、查找与 COW 插入/分裂，不把 B+ 树接入产品挂载或 superblock 发布。

## 1. 节点格式

- magic `AURORAB\0`，version=1，kind（leaf/internal）、height、key count、15 个 u64 key 槽、16 个 u64 value/child 槽、零保留区与 CRC32C。
- 叶节点 height=0，slots 前 count 项为 value；内部节点 height>0，slots 前 count+1 项为 child LBA。
- 内部第 i 个 separator 是右子树最小 key；查找使用 upper-bound，相等 key 进入右子树。
- count 不得超过 15；未使用 key/value/child 槽与保留区必须全零。任何 CRC、形状或高度错误整节点无效。

## 2. COW 插入

- `BlockData` 只暴露对齐扇区读写；`BTree` 通过 `NodeAllocator` 获取新 LBA，不覆盖旧节点。
- 叶插入或值更新写入新叶；满叶 16 项临时拆分左右各 8 项，返回右树最小 key 作为 separator。
- 内部递归替换 child；子分裂时插入 separator/右 child。满内部节点 16 key/17 child 临时拆分，promote 中间 key，左右各持 8 个 key。
- 根分裂时分配新内部根，height 增加 1；旧 root 保持可读，可作为 COW 快照。
- `lookup` 只读，`insert` 成功后才更新进程内 root LBA；I/O、格式或分配错误不伪成功。

## 3. 验证与边界

- 宿主测试覆盖节点往返/4096 位翻转/形状拒绝、100 key 分裂、全量 lookup、值更新、旧 root COW 可读、根 height 增长。
- 变异必须证明：删除 CRC、允许 count>15、忽略子分裂、查找选错 child 会使相应测试变红。
- Python 独立节点解码器与 Rust 发射节点对账；内核 ktest 用 20 key 触发叶/根分裂并逐项查找。
- 尚未接 superblock 发布、文件命名空间、产品挂载、节点回收、并发插入、真实断电或性能结论。

## 4. 实现读数（2026-11-30）

- `host-aurorafs` **78/78**，六包宿主 **418/418**，无 ignored；default 与 fs-rw 内核构建通过。
- 四种变异逐一证红：删节点 CRC、允许 count>15、忽略子分裂、内部查找选错 child；还原后 78/78。
- Rust 发射叶节点与 Python 独立解码对账 PASS；证据 `build/s6-btree-cross-check.log`。
- QEMU `run-421` **96/96 PASS**，16 key 触发根分裂，插入/根分裂/查找/COW 旧 root 四格全真；`fault-aurorafs-store-skip-flush` 的 `run-422` 仍精确红在既有 flush 格，B+ 树格保持真。
- 证据 `build/s6-btree-host-final.log`、`build/s6-btree-mutations.log`、`build/s6-btree-six-host.log`、`build/run-421.log`、`build/run-422.log`。superblock 发布、产品挂载、节点回收与真实断电仍未验证。
- AOCI MCP 仍不可用，索引未更新；原因是服务断开/移除。
