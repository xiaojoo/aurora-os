# ADR-287：AuroraFS 分配器记录扇区与 root 配对事务

状态：**已采纳（2026-11-29，S6 分配器持久化首片）**。关联：ADR-280/282/286。本 ADR 只固定记录扇区、配对恢复与提交顺序；不实现数据块写回、双副本、scrub、产品挂载或真实断电验收。

## 1. 记录扇区

- 每个分配器 metadata 槽占一个 512 字节扇区。
- `[0,128)` 使用 ADR-286 的 `AURORAAL` 记录；`[128,512)` 必须全零。
- 记录内 slot 必须与物理槽一致；CRC32C 只覆盖记录自身的 `[0,124)`，填充区由整扇区解码单独拒绝。
- superblock 与分配器记录使用不同 LBA，禁止复用同一扇区；`BlockStore::new` 对四个 LBA 的两两重复返回 `Refused`。

## 2. 配对恢复

- 只有同时满足“root 有效、record 有效、位图 popcount 等于 used、二者物理槽相同、`root.root_generation == record.generation`”的槽才是候选事务。
- 两个候选均有效时选 root generation 较大者；同代 root 或 record 内容不同视为冲突。
- 新 record 已落而 root 撕裂/未落时，回退到仍配对的旧 root/record；不把最新单边 record 当作已提交事务。
- 任一有效对象存在但没有配对候选时返回 `AllocatorMismatch`；不得猜测默认分配器。

## 3. 提交顺序

调用方必须先完成数据写入与 flush。随后协调器固定执行：

1. 校验新 root generation 严格增加、新 record generation 严格增加、目标为非活动槽、新 root 的 `root_generation` 等于新 record generation；
2. 写非活动槽 record 扇区；
3. flush；
4. 写非活动槽 superblock；
5. flush，只有第二步 flush 成功才返回新事务。

record 写失败不 flush；第一次 flush 失败不写 root；root 写失败不伪提交；第二次 flush 失败不返回成功。恢复端按配对候选回退，不依赖进程内活动槽。

## 4. 验证与边界

- 宿主测试覆盖记录扇区往返/4096 位翻转/非零填充、配对选择、错槽错代、 torn root/record 回退、同代冲突、提交事件顺序与四个失败阶段。
- 变异必须证明：去掉填充校验、跳过第一次 flush、交换 record/root 写入顺序、接受错代配对、接受 popcount/used 不符会使相应测试变红。
- Python 独立解码器与 Rust 发射的同一四扇区事务对账；内核 `KT_AURORAFS_STORE` 在内存块盘上复证顺序、回退和 flush 失败。
- 尚未实现数据写回工人/水位、B-tree、双副本、scrub、100k 真实断电、1000 次更新中断、生产钥匙或产品拒启。

## 5. 实现读数（2026-11-29）

- `host-aurorafs` **47/47**，六包宿主 **387/387**，无 ignored；default 与 fs-rw 内核构建通过。
- Rust 五种变异逐一证红：去填充校验、跳首次 flush、root 先于 record、接受错代配对、接受 popcount/used 不符；Python 独立解码器的填充、配对、计数三种变异也逐一证红，还原后均绿。
- Rust 发射的四扇区与 Python 独立解码对账 PASS；证据 `build/s6-transaction-cross-check.log`。
- QEMU `run-401` **96/96 PASS**，布局/顺序/选择/首 flush 失败/回退五格全真；`fault-aurorafs-store-skip-flush` 的 `run-402` 精确红在顺序=false、首 flush 失败=false、回退=false，判定 FAIL。去掉四 LBA 去重检查的源码变异使 `run-400` 精确红在布局=false，还原后 `run-401` 复绿。
- 证据 `build/s6-transaction-host-final.log`、`build/s6-transaction-mutations.log`、`build/s6-transaction-python-mutations.log`、`build/run-400.log`、`build/run-401.log`、`build/run-402.log`。真实掉电、产品挂载与生产拒启仍未验证。
