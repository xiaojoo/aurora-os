# ADR-286：AuroraFS COW 分配器状态记录与恢复格式

状态：**已采纳（2026-11-29，S6 分配器持久化首片）**。关联：ADR-282。本 ADR 只固定分配器状态的字节编码与恢复校验，不接块设备、flush 或写回工人。

## 1. 128 字节记录

- magic `AURORAAL`，version=1，record bytes=128。
- slot（A/B）、generation、used、32 字节位图（最多 256 块）。
- 保留区必须全零；CRC32C 覆盖 `[0,124)`，校验值位于 124..128。

## 2. 恢复

- 解码拒绝坏 magic/version/长度/保留区/CRC/非法 slot/used>256。
- 恢复拒绝超出 `BLOCKS` 的置位、位图 popcount 与 used 不一致。
- 恢复只替换指定槽并把它设为活动槽；不推断另一槽、不访问磁盘、不保证断电持久性。

## 3. 验证

- 往返、2048 个单比特翻转、used 不符、越界位、非法 slot、恢复后分配/释放。
- 变异：删除 CRC、删除 popcount/used 对账、接受越界位，测试必须红。
- 尚未接 `BlockStore`、双槽写入顺序、flush、写回水位、副本或 scrub。

## 4. 实现读数（2026-11-29）

- `host-aurorafs` **34/34**，六包宿主测试 **374/374**，无 ignored。
- 变异逐一证红：跳过 CRC 使单比特翻转用例红在 `12:0`；跳过 popcount/used 对账使计数不符用例红；跳过容量位校验使越界位用例红。每次恢复源码后重新通过。
- 证据 `build/s6-alloc-record-host.log` 与 `build/s6-alloc-record-mutations.log`；记录只完成字节格式与内存恢复，不构成磁盘持久化或断电恢复证明。
