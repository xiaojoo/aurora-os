# ADR-292：AuroraFS 双副本 scrub 与原位修复

状态：**已采纳（2026-11-29，S6 scrub 首片）**。关联：ADR-291。本 ADR 只固定一次同步 scrub 的校验与修复，不创建周期调度器、后台线程或并发 scrub。

## 1. 好副本前提

- 主数据头是定位副本的唯一入口；主头损坏时无法可信取得 replica_lba，返回 `PrimaryHeader`，不扫描全盘猜副本。
- 主头有效且 payload 校验通过时，可重建损坏的副本头并重写副本 payload。
- 主/副本头都有效且互指、同代、同形状时，若只有一端 payload 损坏，可从好端原位修复坏端。
- 两端 payload 都损坏返回 `BothPayload`；任何修复前都不覆盖唯一好副本。

## 2. 修复顺序与结果

- 修复坏 payload：写坏端完整 payload 扇区→flush；不修改 root/allocator metadata。
- 修复坏副本头：用主头字段生成指向主头的 v2 副本头→写副本头→写主 payload 的完整扇区→flush。
- 返回 `Clean`、`PrimaryRepaired` 或 `ReplicaRepaired`；修复后调用方应再次读取校验。
- 写或 flush 失败返回原 I/O 错误，不返回已修复。

## 3. 验证与边界

- 宿主测试覆盖 clean、主 payload 修复、副本 payload 修复、副本头修复、主头拒绝、双 payload 坏拒绝、修复 flush 失败。
- 变异必须证明：修复写错端、双坏仍修复、跳过修复 flush、主头坏时猜副本会使相应测试变红。
- 内核 `KT_AURORAFS_STORE` 在内存块盘上复证主/副本 payload 修复与修复后双端读取；负样本沿用跳过 flush 特性。
- 尚未实现周期 scrub、并发控制、坏块重映射、后台线程、B-tree、100k 真实断电或产品挂载。

## 4. 实现读数（2026-11-29）

- `host-aurorafs` **72/72**，六包宿主 **412/412**，无 ignored；default 与 fs-rw 内核构建通过。
- 四种变异逐一证红：修复写错端、双 payload 坏仍报告 clean、跳过修复 flush、主头坏时猜副本；还原后 72/72。
- QEMU `run-416` **96/96 PASS**，clean/主 payload 修复/副本 payload 修复/副本头修复/双坏拒绝/主头拒绝六格全真；`fault-aurorafs-store-skip-flush` 的 `run-417` 精确红在三种修复格。
- 证据 `build/s6-scrub-host.log`、`build/s6-scrub-mutations.log`、`build/s6-scrub-six-host.log`、`build/run-416.log`、`build/run-417.log`。周期 scrub、并发、真实断电与产品挂载仍未验证。
- AOCI MCP 在本片收尾时已不可用，索引未更新；原因是服务断开/移除。
