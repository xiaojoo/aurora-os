# ADR-290：AuroraFS 有界写回队列与高低水位

状态：**已采纳（2026-11-29，S6 写回首片）**。关联：ADR-287/289。本 ADR 固定暂存对象、FIFO pump 与水位策略，不创建后台线程、不改变锁序，也不宣称产品写回工人已运行。

## 1. 暂存与提交

- `stage_data_object` 只写数据头与 payload，不 flush、不写 record/root，返回 `StagedObject`。
- `commit_staged_object` 先 flush 暂存数据，再调用 ADR-287 的 record→flush→root→flush；只有完整成功才返回新 `TransactionSelection`。
- 暂存对象保存 data LBA、payload bytes、下一 root 与 allocator record；payload 已写入块设备，队列不复制大块数据。

## 2. 有界 FIFO

- `WritebackQueue<const N>` 固定 N 个槽，FIFO 保存暂存对象与 dirty bytes。
- `low_watermark` 是建议启动 pump 的阈值，`high_watermark` 是接纳上限；要求 `0 < low <= high`。
- 入队后 dirty bytes 超过 high 返回 `Backpressure`，不改变队列；`writeback_needed` 在 dirty bytes 达到 low 时为真，`backpressured` 在达到 high 时为真。
- `pump` 只提交队首。成功才弹出并按 payload sectors×512 减少 dirty bytes、前移队列；失败保留队首与 dirty bytes，调用方可在修复 I/O 后重试同一项。
- 多个暂存对象必须形成以前一事务为 current 的链；队列不猜测或跳过中间提交。

## 3. 验证与边界

- 宿主测试覆盖暂存不 flush、水位边界、超限背压、FIFO/链式提交、失败保留队首与重试、容量上限。
- 变异必须证明：pump 失败仍弹队、dirty bytes 不减少、入队超 high 仍接纳、commit 跳过数据 flush 会使相应测试变红。
- 内核 `KT_AURORAFS_STORE` 在内存块盘上验证暂存→入队→pump→读取；负样本沿用跳过 flush 特性。
- 尚未创建后台线程/定时器、未接产品挂载、未实现并发写回、副本/scrub、100k 真实断电或 1000 次更新中断。

## 4. 实现读数（2026-11-29）

- `host-aurorafs` **62/62**，六包宿主 **402/402**，无 ignored；default 与 fs-rw 内核构建通过。
- 四种变异逐一证红：pump 失败仍弹队、成功不减少 dirty bytes、入队超过 high 仍接纳、commit 跳过暂存数据 flush；还原后 62/62。
- QEMU `run-412` **96/96 PASS**，暂存/入队/pump/失败重试四格全真；`fault-aurorafs-store-skip-flush` 的 `run-413` 精确红在 pump 与失败重试。
- 证据 `build/s6-writeback-host.log`、`build/s6-writeback-mutations.log`、`build/s6-writeback-six-host.log`、`build/run-412.log`、`build/run-413.log`。后台线程、产品写回、并发、真实断电与更新中断仍未验证。
