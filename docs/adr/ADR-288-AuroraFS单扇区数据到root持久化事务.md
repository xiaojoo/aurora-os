# ADR-288：AuroraFS 单扇区数据到 root 的持久化事务

状态：**已采纳（2026-11-29，S6 数据写回首片）**。关联：ADR-280/287。本 ADR 只固定一个 512 字节数据扇区与分配器/root 的原子发布顺序，不实现多扇区对象、B-tree、写回工人或水位。

## 1. 数据接口

- 新增 `DataStore: RecordStore`，只增加 `write_data(lba, &[u8; 512])`。
- 数据 LBA 不得与两个 superblock 或两个 allocator record 扇区重叠；`BlockStore` 在写入前以全盘 LBA 检查，重叠返回 `Refused`。
- 本片只接受单扇区数据，避免在 superblock 尚无数据长度字段时假装多扇区已经可恢复。

## 2. 提交顺序

`publish_data_transaction` 先校验 `next.root_lba == data_lba`，随后固定执行：

1. 写数据扇区；
2. flush；
3. 调用 ADR-287 的 `publish_transaction`，完成 record→flush→root→flush。

数据写失败不 flush；数据 flush 失败不写 record/root；后续失败沿用 ADR-287 的配对回退语义。只有三次 flush 全部成功才返回新事务。

## 3. 验证与边界

- 宿主测试覆盖六步事件顺序、数据写失败、数据 flush 失败、root 指向非数据 LBA；变异删除数据 flush、交换数据与 root 顺序、取消 root 绑定必须证红。
- 内核块盘测试覆盖数据写入、三次 flush、读回字节与元数据重叠拒绝；重叠检查的源码变异必须使布局格变红。
- 尚未实现数据校验和、双副本、scrub、多扇区对象、B-tree、写回工人/水位、100k 真实断电或 1000 次更新中断。

## 4. 实现读数（2026-11-29）

- `host-aurorafs` **51/51**，六包宿主 **391/391**，无 ignored；default 与 fs-rw 内核构建通过。
- 三种宿主变异逐一证红：删除数据 flush、root 先于数据、取消 `root_lba == data_lba` 绑定；还原后 51/51。
- QEMU `run-406` **96/96 PASS**，数据顺序/回读/选择/重叠拒绝/数据 flush 失败/回退六格全真；`fault-aurorafs-store-skip-flush` 的 `run-407` 精确红在顺序、数据 flush 失败与回退，重叠拒绝仍为真。
- 去掉数据区元数据重叠检查的源码变异使 `run-405` 精确红在重叠拒绝=false，还原后 `run-406` 复绿。
- 证据 `build/s6-data-host.log`、`build/s6-data-mutations.log`、`build/s6-data-six-host.log`、`build/run-405.log`、`build/run-406.log`、`build/run-407.log`。真实掉电、多扇区对象、写回工人与产品挂载仍未验证。
