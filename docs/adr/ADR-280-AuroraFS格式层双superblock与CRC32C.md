# ADR-280：AuroraFS 格式层双 superblock、CRC32C 与 root snapshot 选择

状态：**已采纳（2026-11-29，S6 首片）**。关联：ADR-278 R4；本 ADR 只固定可独立验证的磁盘格式与选择语义，不宣称块 I/O、掉电持久化、A/B 更新或生产拒启已完成。

## 1. 范围与模块接口

新增纯 `no_std` 模块 `host-aurorafs`，接口只有三项：

- `encode_slot(&Superblock, &mut [u8; 512]) -> Result<(), FormatError>`；
- `decode_slot(&[u8]) -> Result<Superblock, FormatError>`；
- `select_latest(&[u8], &[u8]) -> Result<Selection, FormatError>`。

模块隐藏 CRC32C、字段偏移、保留区校验、双槽撕裂回退与同代冲突判定。内核以后的 AuroraFS 适配器与宿主机验证器共用同一格式实现；Python 解码器是第二台独立仪器，不反向定义格式。

## 2. 512 字节槽布局

所有多字节整数按小端编码：

| 偏移 | 长度 | 字段 |
|---|---:|---|
| 0 | 8 | magic `AURORAFS` |
| 8 | 2 | format version = 1 |
| 10 | 2 | header bytes = 512 |
| 12 | 4 | feature flags |
| 16 | 8 | generation |
| 24 | 8 | root LBA |
| 32 | 8 | root generation |
| 40 | 8 | snapshot id |
| 48 | 8 | snapshot parent id（0 表示无父快照） |
| 56 | 452 | 保留区，必须全零 |
| 508 | 4 | CRC32C(Castagnoli)，覆盖 `[0, 508)` |

`generation` 是单调递增的发布代；`root_lba/root_generation` 是 O(1) root 指针；`snapshot_id/parent` 只描述快照身份，不在本片实现快照分配或回收。

## 3. 校验与选择

1. magic、version、header bytes、保留区、长度与 CRC32C 任一不符即整槽无效。
2. 两槽都有效时选 generation 较大者；generation 相同但字段不同视为冲突，拒绝任意选择。
3. 新槽撕裂或损坏时，若旧槽仍有效则回退旧槽，并返回 `Fallback` 原因。
4. 两槽都无效返回 `NoValidSlot`；不得用全零、默认值或“最后写入者”猜 root。
5. 本片不读取设备、不写盘、不提供 flush； therefore 不证明数据先于 root 持久化，也不把“选择成功”称为崩溃恢复成功。

## 4. 验证与负样本

- CRC32C KAT：`123456789 -> 0xe3069283`。
- 编码往返与 Python 独立解码一致。
- 512 字节逐位翻转（4096 个单比特样本）每个都必须被拒绝。
- 新槽任意字节撕裂/清空时回退旧槽；同代不同内容必须冲突；双槽全坏必须拒绝。
- 变异：不覆盖保留区或漏算 CRC 输入长度，相关测试必须红；Python 侧改错字段偏移必须与 Rust 结果不一致。

## 5. 边界

- 不新增 syscall、锁、unsafe 或内核模块依赖。
- 不实现 COW 分配器、B-tree、双数据副本、scrub、写回水位、A/B 状态机或 TPM。
- 生产 fail-closed 仍等 ADR-011、槽位身份与生产钥匙；真机与真实断电未验证。

## 6. 实现读数（2026-11-29）

- `host-aurorafs` 宿主测试 **6/6**：KAT、往返、4096 单比特翻转、撕裂回退、同代冲突、双槽全坏、保留区校验。
- Rust `emit` 示例与独立 Python 解码器对同一双槽逐字段一致；Python 自测 PASS。
- 变异证红：Rust 删除保留区校验使对应测试红；Python 对调 root 字段偏移使自测红；还原后均绿。
- 宿主五包 **338/338**，`check` **23/23**。本片仍未接内核或块 I/O。

## 7. 持久化前置：Block::flush 与 AHCI FLUSH CACHE EXT

- `Block` 新增 `flush()`：默认 `NotSettled`（没有持久化保证），`PartitionView` 原样转发，`MemDisk` 立即成功，AHCI 实现非数据 `ATA_FLUSH_CACHE_EXT(0xEA)` 命令。
- AHCI 复用同一命令构造、`PxCI` 发射、D2H/状态完成取证与错误隔离路径；非数据命令 `PRDTL=0`、`PRDBC=0`，不改变读/写命令语义。
- `ahci-scratch` 新增 `t_ahci_flush`：写图案→flush→计数+1→回读逐字节一致，`run-387` PASS；`fault-ahci-flush-timeout` 使 `完成=false 计数=false`，`run-388` 精确红。
- 该读数只证明命令完成与内容回读，**不证明真实掉电后的持久性**；100k 断电仍需真机/独立断电仪器。

## 8. Root 发布协调器

- 新增 `Store` 适配器接口（`read_slot/write_slot/flush`）与 `read_latest` / `publish_root`。`publish_root` 只接受严格更新的 generation，写非活动槽后再 flush；写失败不 flush，flush 失败不宣称提交成功。
- 调用方必须先完成数据 flush；本模块不猜测数据是否持久化。写后 flush 的顺序由测试记录写入计数证明，交换顺序会使两个测试变红。
- `host-aurorafs` 现为 **10/10**；宿主五包 **342/342**，`check 23/23`。

## 9. 内核块设备适配器

- 新增 `filesystem::aurorafs::BlockStore`，把 `Block::{read_sectors,write_sectors,flush}` 适配为 `host_aurorafs::Store`；槽 LBA 由调用方给出，格式层仍独占编码与选择语义。
- 新增 `KT_AURORAFS_STORE`：内存块盘上完成初读、非活动槽发布、flush 计数、新代选择与 flush 失败不伪提交，`run-390` PASS。
- `fault-aurorafs-store-skip-flush` 使 `flush=0` 且失败不伪提交格为 false，`run-391` 精确红。真实 AuroraFS 分配器、COW 与产品挂载仍未接入。
