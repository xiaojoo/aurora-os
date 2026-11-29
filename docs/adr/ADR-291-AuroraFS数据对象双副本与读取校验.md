# ADR-291：AuroraFS 数据对象双副本与读取校验

状态：**已采纳（2026-11-29，S6 双副本首片）**。关联：ADR-289/290。本 ADR 只固定双副本数据头、发布与读取校验，不实现自动修复、周期性 scrub 调度或写回工人。

## 1. 数据头 v2

- 保留 v1 解码；v2 使用相同 magic 与布局，在偏移 36 增加 8 字节 `replica_lba`，version=2。
- v1 的 `[36,508)` 必须全零且 `replica_lba=0`；v2 的 `[44,508)` 必须全零。
- `replica_lba` 指向对端数据头，主副本 root 指向主数据头；两端 header 的 generation、payload bytes/sectors、payload CRC 必须一致，并互相指向对方。

## 2. 发布

- 主副本与副本各自拥有连续的数据头+payload；两者 LBA 范围不得重叠，也不得覆盖元数据。
- 顺序：写主头→写主 payload→写副本头→写副本 payload→一次 flush→record→flush→root→flush。
- 任一端写入失败不 flush、不提交 metadata/root；数据 flush 失败不写 record/root。

## 3. 读取与损坏分类

- 读取主头后，v2 必须给出非零且不等于主 LBA 的副本 LBA；读取副本头并校验互指、同代、同长度、同 CRC。
- 分别读取两端完整 payload 并校验零填充与 payload CRC。
- 单端 header 损坏返回 `PrimaryHeader` 或 `ReplicaHeader`；单端 payload 损坏返回 `PrimaryPayload` 或 `ReplicaPayload`；互指/代际/形状不一致返回 `ReplicaMismatch`。
- 本片不自动用Good副本覆盖坏副本，不宣称 scrub 已运行。

## 4. 验证与边界

- 宿主测试覆盖 v1 兼容、v2 往返/4096 位翻转、双副本发布顺序、正常读取、主/副本 header 与 payload 损坏、错代、错互指、重叠 LBA、写入/flush 失败。
- 变异必须证明：跳过副本写入、跳过副本读取校验、接受错代、接受单端 payload 损坏会使相应测试变红。
- 内核 `KT_AURORAFS_STORE` 在内存块盘上复证双副本发布/读取与单端损坏分类；负样本沿用跳过 flush 特性。
- 尚未实现自动修复、周期性 scrub、后台线程、B-tree、100k 真实断电、1000 次更新中断或产品挂载。

## 5. 实现读数（2026-11-29）

- `host-aurorafs` **67/67**，六包宿主 **407/407**，无 ignored；default 与 fs-rw 内核构建通过。
- 四种变异逐一证红：跳过副本写入、跳过副本头/代际校验、接受主头错代、接受副本 payload 损坏；还原后 67/67。
- Rust 发射的主头+两扇区 payload+副本头+两扇区 payload 与 Python 独立解码/校验对账 PASS；证据 `build/s6-replica-cross-check.log`。
- QEMU `run-414` **96/96 PASS**，双副本顺序/回读/主 payload 拒绝/副本 payload 拒绝/重叠拒绝五格全真；`fault-aurorafs-store-skip-flush` 的 `run-415` 精确红在顺序。
- 证据 `build/s6-replica-host.log`、`build/s6-replica-mutations.log`、`build/s6-replica-six-host.log`、`build/run-414.log`、`build/run-415.log`。自动修复、周期性 scrub、真实断电与产品挂载仍未验证。
