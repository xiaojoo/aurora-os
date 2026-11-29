# ADR-289：AuroraFS 多扇区数据对象头与校验

状态：**已采纳（2026-11-29，S6 数据对象首片）**。关联：ADR-280/288。本 ADR 只固定可校验的多扇区数据对象及其发布/读取，不实现 B-tree、副本、scrub 调度或写回工人。

## 1. 数据头

root LBA 指向一个 512 字节 `AURORAD` 数据头，payload 从下一 LBA 连续存放：

| 偏移 | 长度 | 字段 |
|---|---:|---|
| 0 | 8 | magic `AURORAD\0` |
| 8 | 2 | version = 1 |
| 10 | 2 | header bytes = 512 |
| 12 | 4 | 保留，必须全零 |
| 16 | 8 | generation，必须等于 root/allocator generation |
| 24 | 4 | payload bytes |
| 28 | 4 | payload sectors = ceil(payload bytes / 512) |
| 32 | 4 | payload CRC32C，只覆盖有效 payload bytes |
| 36 | 508 | 保留，必须全零 |
| 508 | 4 | header CRC32C，覆盖 `[0,508)` |

payload 必须非空；最后一扇区有效长度之后的填充字节必须全零。所有长度与 LBA 加法使用 checked 运算。

## 2. 发布与读取

- `DataStore` 的读写扇区接口接受非空、512 字节对齐的切片；块盘适配器拒绝越界/未对齐形状，并拒绝数据范围与四个元数据扇区重叠。
- 发布顺序：写数据头→写 payload→flush→record→flush→root→flush。头与 payload 均属于新对象，旧 root 在最终提交前继续指向旧对象。
- 新对象 generation 必须等于新 record/root generation，`root_lba` 必须等于数据头 LBA。
- 读取/scrub 原语按数据头分配调用方缓冲，读取完整 payload 扇区并校验 header CRC、generation、长度、填充零与 payload CRC；任一不符返回显式错误。

## 3. 验证与边界

- 宿主测试覆盖数据头往返、4096 位翻转、payload 位翻转、截断、非零填充、错代、发布事件顺序、读取校验与重叠拒绝。
- 变异必须证明：删除 header CRC、删除 payload CRC、接受非零填充、跳过数据 flush、接受错代会使相应测试变红。
- 尚未实现 B-tree、双副本、周期性 scrub、写回水位、100k 真实断电、1000 次更新中断或产品挂载。

## 4. 实现读数（2026-11-29）

- `host-aurorafs` **57/57**，六包宿主 **397/397**，无 ignored；default 与 fs-rw 内核构建通过。
- Rust 五种变异逐一证红：删 header CRC、删 payload CRC、接受非零填充、跳对象数据 flush、接受错代；Python 独立解码器的 header CRC、payload CRC、填充三种变异也逐一证红。
- Rust 发射的数据头与两扇区 payload 同 Python 独立解码/校验对账 PASS；证据 `build/s6-data-object-cross-check.log`。
- QEMU `run-410` **96/96 PASS**，对象顺序/回读/填充篡改拒绝/数据 flush 失败/回退五格全真；`fault-aurorafs-store-skip-flush` 的 `run-411` 精确红在顺序、数据 flush 失败与回退。
- 证据 `build/s6-object-host.log`、`build/s6-object-mutations.log`、`build/s6-object-python-mutations.log`、`build/s6-object-six-host.log`、`build/run-410.log`、`build/run-411.log`。真实掉电、B-tree、副本、周期性 scrub 与产品挂载仍未验证。
