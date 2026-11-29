# ADR-297：AuroraFS `/aurora` 只读产品适配

状态：**已采纳（2026-11-30，S6 产品挂载首片）**。关联：ADR-114/258/287/289/294/296。本 ADR 只增加 `/aurora` 只读后端，不改变 FAT `/`、`/w`、syscall 号或现有 StatV1/DirentV1 布局。

## 1. 挂载与身份

- 新增 `aurorafs-ro` 特性；开启且存在 `fs-open` 时，静态挂载表增加 `/aurora`，固定 AHCI 口 2、只读。
- 四个元数据 LBA 固定为 0/1（superblock A/B）与 2/3（allocator record A/B），数据区从 LBA 16 起。
- 每次 open/read/readdir 用 `read_transaction` 重新选择配对 root/record，并用 `Namespace::mount` 打开现有 B+ 树；不创建空树、不写盘。
- Aurora 句柄不使用 FAT `VfsNode`/dentry/inode 表，不新增锁；盘 I/O 继续在 `HANDLE(35)` 外执行。

## 2. 紧凑句柄状态

- `AuroraCursor` 保存口、四个元数据 LBA、root LBA、generation、文件数据 LBA、长度、位置与增量 payload 校验器；全 Copy、无大数组。
- `AuroraDirState` 保存同一卷身份与 scanned 计数；每次 advance 从 B+ 树头扫描并跳过已读项，沿用 FAT `DirState` 的低内存策略。
- `ObjRef` 增加 `AuroraFile/AuroraDir`，共享游标格与读票增加 Aurora 变体；`dup` 共享同一游标，close/revoke 复用现有引用计数路径。
- 写意图在挂载表直接拒绝；`fs-rw` 下 `begin_write/write_chunk` 对 Aurora 句柄显式拒绝。

## 3. 流式读取与校验

- 文件 open 读取 `AURORAD` 头并建立增量 CRC32C 校验器；read 按扇区推进，只复制调用方请求区间，EOF 时完成整份 payload CRC 与尾扇区零填充校验。
- seek 重建校验器并重新扫描前缀到新位置；任何读取/CRC/根代际不符都不提交游标。
- 首版文件大小限制为 u32，路径/inode 使用 ADR-296 的 255 字节上限；不引入页缓存。

## 4. ABI 与错误

- StatV1/DirentV1 魔数、版本、长度与偏移不变；Aurora 记录在 attr/flags 置 `0x80` 后端标志，时间/FAT 专属字段为零，inode LBA 不冒充 FAT cluster。
- `VfsError` 增加 `Aurora` 映射为 `EIO`；具体成因在 Aurora 适配层写串口，不合并成“文件不存在”。
- 不新增 syscall、不改变 FAT 错误码或现有记录字节。

## 5. 验证与边界

- 内核存储 ktest 用内存块盘发布命名空间对象，经 `/aurora` 后端验证 open/read/seek/readdir/dup/写拒绝与损坏拒绝。
- 产品夹具由 Rust `mkfs` 示例生成，Python 独立解码器复核；新增 QEMU 探针与矩阵行。
- 变异必须证明：绕过 root/record 配对、跳过 payload CRC、允许 Aurora 写、readdir 跳过 entry count 会使相应判据红。
- 尚未实现 Aurora 可写、页缓存、并发挂载、自动 scrub、真实断电、生产签名更新或安全启动。

## 6. 实现读数（2026-11-30）

- `host-aurorafs` **90/90**，六包宿主 **430/430**，无 ignored；default、fs-open、fs-rw、aurorafs-ro、fs-rw+aurorafs-ro、block-notify 六种构建通过。
- 产品镜像由 `mkfs` 示例生成，包含可回退的 A 代与已提交 B 代；Python `aurorafs_image_verify.py` 独立校验两代 root/manifest/B+ 树/inode/payload，篡改 payload 一字节精确报 `payload_checksum`。
- QEMU `run-634` **177/177 PASS**，`aurorafs-product` 的读/stat/seek/尾/dup/close/readdir/写拒绝八格全真；`aurorafs-mount` 另覆盖 root 漂移、payload 损坏、seek/read 失败原子性与长名布局。判定表增加 `/aurora` 行，总行数 109。
- 独立代码审查修复五项：Aurora `dup` 票增加 cursor revision，过期读/seek 票返回 Stale；B+ scan 改固定 64 层迭代栈；目录只枚举直接子项且不返回自身；Python 验证器逐项核对 key/path hash、顺序与完整 entry 集合；宿主按 Cargo 特性闭包为 `aurorafs-ro` 自动装配 deep 卷。恢复后 `run-769` **177/177 PASS**，产品新增并发/seek冲突/子目录范围证人。
- 变异：忽略 root 漂移使 `run-432` 的 root 漂移拒绝格红；跳过 payload finish 使 `run-433` 的损坏拒绝格红；把 `/aurora` 挂载改为可写使 `run-437` 的写拒绝格红；取消长名截断使 `run-477` 的长名格红；在校验前提交游标位置使 `run-478` 的损坏原子格红。还原后 `run-434/438/479` 复绿。
- 代码审查另修复并证红：取消 inode 请求路径精确核对、padding 错误时部分提交 CRC、mkfs 分配器把已占 LBA 留空、`aurorafs-ro` 不依赖 `fs-open`、矩阵正则组号越界；证据 `build/s6-aurora-review-host-mutations.log`、`build/s6-aurora-bitmap-mutant.log`、`build/s6-aurora-feature-mutant.log`、`build/s6-aurora-regex-mutant.log`。
- 第二轮审查修复并证红：删 cursor revision 守卫使 `run-759` 的并发/seek冲突格红；放宽 B+ 扫描高度使 255 层坏树测试红；绕过直接子项过滤使 `run-766` 范围格红；改 root leaf key 并重算 CRC 被 Python 精确拒绝；绕过特性闭包使 `run-768` 少挂一盘并产生 18 个失败。还原后 `run-760/769` 复绿，坏树测试与独立验证器复绿。
- 第三轮复查补目录票 revision：两张同代目录票交错返回同一项时，先提交者推进游标，后提交者返回 Stale；删守卫使 `run-771` readdir 格红，`run-772` 复绿。宿主改为从 `kernel/Cargo.toml` 递归计算真实特性闭包；`fs-dirloc` 单跑 `run-773/775` **185/185 PASS**，破坏闭包使 `run-774` 少挂可写卷并 17 格失败。
- 证据 `build/s6-aurora-mount-mutations.log`、`build/s6-aurora-write-mutant.log`、`build/s6-aurora-write-restored.log`、`build/s6-aurora-image-mutant.log`、`build/run-634.log`、`build/s6-cursor-mutant.log`、`build/s6-cursor-restored.log`、`build/s6-btree-depth-mutant.log`、`build/s6-dir-scope-mutant.log`、`build/s6-verifier-key-mutant.log`、`build/s6-aurora-closure-mutant.log`、`build/s6-aurora-closure-restored.log`、`build/s6-dir-ticket-mutant.log`、`build/s6-dir-ticket-restored.log`、`build/s6-feature-graph-mutant.log`、`build/s6-feature-graph-restored.log`。完整矩阵当轮 105/109，四条偏差均同 ELF 单跑 PASS（run-750/751/752/753），按仓库规则清除后 **109/109 符合**；最终源码重跑 `build/s6-final-matrix.log` **109/109 全部符合、零偏差**，Aurora 行 `run-890` **177/177 PASS**，真实掉电与生产签名更新仍未验证。
- Miri（nightly + `-Zmiri-strict-provenance`，8 测试线程）六包 **425/425 PASS**：aurorafs 90、fw 70、initramfs 67、pvclock 8、svc 60、tcp 130；普通宿主 430 与 Miri 425 的 5 例差为既有性质测试缩减。首轮唯一失败是 Miri 样本缩到 0..19 后测试仍查 key 42 的夹具错误，改为随样本集选择更新键后单跑 1/1、完整 Miri 425/425；证据 `build/s6-miri.log` / `build/s6-miri-btree-fixed.log`。
- 六目标 fuzz 各 600 秒、全部退出 0：cpio_newc 362,438,918、tcp_reasm 329,096,362、tcp_sack 212,190,305、fw_parse 349,788,909、fw_verify 205,501,437、svc_unit 227,040,651；证据 `build/s6-fuzz-*.log` 与各 `.rc`。
- AOCI MCP 仍不可用，索引未更新；原因是服务断开/移除。
