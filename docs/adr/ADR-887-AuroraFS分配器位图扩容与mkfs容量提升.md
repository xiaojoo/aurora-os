# ADR-887：AuroraFS 分配器位图扩容与 mkfs 容量提升

状态：已采纳（2026-12-28 使用者批准「继续做分配器位图扩容和 mkfs 容量提升」；实测读数以文末补记为准）
关联：ADR-287（512 字节 `AURORAAL` 分配器记录）、ADR-289（单扇区数据事务与 `ALLOC_BLOCKS=128`）、ADR-297（mkfs 产品卷与 Python 独立校验器）、ADR-885（`rootfstype=aurorafs` 与 64 KiB 共享写缓存上限）、ADR-886（发现 BusyBox 309 KiB 写入因 128/256 块位图失败）

## 一、背景与问题

ADR-886 在 QEMU 实测中发现：`host-aurorafs` 的 `AllocatorRecord`（`AURORAAL` v1）只有 4 个 `u64` 位图字（32 字节，位于记录偏移 32..64），硬上限为 **256 个扇区块**（LBA 0..255，共 128 KiB 可寻址空间）；内核 `kernel/src/filesystem/aurorafs.rs` 的 `ALLOC_BLOCKS = 128` 又进一步把每次写事务恢复的 `CowAllocator` 限制在 **128 块**（LBA 0..127，扣除 0..18 等元数据占用后仅剩约 109 个扇区 ≈ 54 KiB 可写）。

`CowAllocator` 的块号直接等于盘上的绝对扇区号 LBA（mkfs 用 `(0, 18)` 等已占用区间把 superblock / 记录 / 清单 / inode 等元数据扇区钉在位图里，防止数据分配覆盖元数据）。因此 309 KiB 的 `busybox.elf`（payload 604 扇区 + 1 数据头扇区，连同 inode/manifest/B+树节点约需 610+ 个 LBA）在现有格式下必然 `NoSpace`。

## 二、裁决方案

### 1. `AURORAAL` 记录格式 v2（仍保持单 512 字节扇区，不改 `RecordStore` trait）

不引入跨多扇区记录或外置位图块：保留 `RecordStore` 的 `[u8; SLOT_BYTES]` 单扇区读写接口、`SLOT_A=0 / SLOT_B=1 / RECORD_A=2 / RECORD_B=3` 槽位布局以及全部 `BlockStore` 缓存失效语义不变，把位图放进一个完整 512 字节扇区。

| 字节偏移 | 长度 | 字段 | v2 取值 / 规则 |
|---|---|---|---|
| 0..8 | 8 | magic | `AURORAAL`（不变） |
| 8..10 | 2 | version | **2**（v1 为 1） |
| 10..12 | 2 | record_bytes | **512**（v1 为 128） |
| 12 | 1 | slot | 0=A，1=B（不变） |
| 13..16 | 3 | reserved | 全 0（不变） |
| 16..24 | 8 | generation | u64 LE（不变） |
| 24..28 | 4 | used | u32 LE，`0 <= used <= 2048` |
| 28..32 | 4 | reserved | 全 0（不变） |
| 32..288 | 256 | bitmap | **32 个 u64 LE（2048 位）**，bit `b` 对应 LBA `b` |
| 288..508 | 220 | reserved | **全 0**（非零回 `RecordError::Reserved`） |
| 508..512 | 4 | crc32c | `crc32c(bytes[0..508])`（与 superblock `CHECKSUM_OFFSET=508` 一致） |

- 常量：`RECORD_VERSION = 2`、`RECORD_BYTES = 512`、`RECORD_CHECKSUM_OFFSET = 508`、`BITMAP_WORDS = 32`、`BITMAP_BLOCKS = 2048`（均不以 `MAX_` 为前缀：它们是固定盘上格式常量而非容量取舍旋钮，且 `BITMAP_WORDS`/`BITMAP_BLOCKS` 不需要进 `capacity-baseline.toml`）。
- `AllocatorRecord.bitmap` 与 `CowAllocator` 内部 `State.bitmap` 统一为 `[u64; 32]`。`CowAllocator::<BLOCKS>::new()` 断言 `0 < BLOCKS && BLOCKS <= BITMAP_BLOCKS`；`BLOCKS` 仍允许取小于 2048 的值（既有宿主/ktest 里 `CowAllocator::<8>/<16>/<128>/<256>` 全部继续可用），`restore_record` 继续严格拒绝超出 `BLOCKS` 的置位位与 `popcount != used`。
- `RECORD_BYTES == SLOT_BYTES == 512`：记录本体占满整个扇区且全部被 CRC32C 覆盖，不再有记录外的扇区尾部 padding 区；`RecordError::Padding` 随之移除（仓内无外部引用），`decode_record_sector` 直接委托 `decode_record`。
- **旧 v1 格式策略：显式拒绝（fail-closed）**。v1 记录 version=1、record_bytes=128，v2 解码器在版本字段处即返回 `RecordError::Version`，绝不把 v1 的 4 字位图补零后猜测性当作 v2 继续写盘（避免新旧格式混写造成静默损坏）。所有 AuroraFS 测试/产品卷由 `mkfs` 重新生成，`tools/aurora.py` 的 `ensure_aurorafs_image()` 每次运行都会重跑 `mkfs` 并用 Python 第二仪器校验。

### 2. 内核与 mkfs 容量

- 内核 `kernel/src/filesystem/aurorafs.rs`：`ALLOC_BLOCKS` 由 128 改为 `host_aurorafs::alloc::BITMAP_BLOCKS`（**2048**），LBA 0..2047 共 1 MiB 可寻址空间（扣除元数据占用后约 1.99k 扇区可用），足以容纳多个 309 KiB BusyBox 级文件加元数据。
- `crates/host-aurorafs/examples/mkfs.rs`：镜像由 `ImageStore::new(4096)`（2 MiB）改为 `ImageStore::new(2048)`（**2048 扇区 = 1 MiB**）。这样镜像内每一个 LBA（0..2047）都在分配器位图覆盖范围内，不存在「盘上有这个扇区但位图管不到」的尾部盲区。既有 LBA 布局（superblock 0/1、allocator record 2/3、new root manifest 4/5、old root manifest 6/7、inode 10..12、new B+树节点 64..66、数据 32..38）完全不变，且均在位图占用区间内。
- 不改动 `MAX_OBJECT_BYTES`（仍为 1 MiB，`write_file` 直写事务路径经 ADR-386 分块写入支持 309 KiB）；本片也不抬高共享写缓存 `MAX_CACHED_FILE_BYTES = 64 KiB`——大于 64 KiB 的落盘验证走 `write_file` 同步事务接口，ring3 22/25/10 号读回路径验证大文件跨扇区读取。

### 3. Python 第二仪器同步

- `tools/aurorafs_verify.py`：`RECORD_BYTES = 512`、`RECORD_CHECKSUM_OFFSET = 508`、`BITMAP_WORDS = 32`、`BITMAP_BLOCKS = 2048`；`encode_record` / `decode_record` 校验 32 个 u64 字、`used <= 2048`、保留区 `288..508` 全零；自测覆盖 v1 记录（version=1/len=128）拒绝、`used > 2048` 拒绝、32 字位图往返以及全扇区 512×8 位翻转拒绝。
- `tools/aurorafs_image_verify.py`：额外断言镜像总扇区数等于 `BITMAP_BLOCKS`（2048），且选中/回退分配器记录的位图字数与占用区间正确。

## 三、判据与变异设计

1. 宿主 `cargo test -p host-aurorafs` 全量通过（含新增：跨旧 256 块边界分配 605 块连续区间、`record`/`restore_record` 跨代恢复后位图与 `used` 完全一致且继续分配不与已分配区间重叠、超 2048 块分配返回 `InvalidCount`、v1 版本记录拒绝、保留区非零拒绝）。
2. Python `aurorafs_verify.py --self-test` 通过（`check-aurorafs-format` 门禁包含在内）；`mkfs` 产物经 `aurorafs_image_verify.py` 独立校验通过。
3. QEMU `aurorafs-rw` 档 PASS(33)（默认档同样回归 PASS）：在既有 `t_aurorafs_exec_elf`（不新增 ktest 条目，避免改变判定表 ktests 总数与锚点）中增加 BusyBox 落盘判据：将 `kernel/fixtures/busybox.elf`（308,848 字节）经 `afs::write_file` 写入卷上独立路径 `/BBTEST.BIN`（若已存在则按 inode 覆写），从盘上重新 `open` 并按块读回，逐字节比对全部 308,848 字节一致，同时核对分配器 `used` 增长超过 256 块（证明确实分配到了旧 256 块上限之外）。
4. 变异证红：至少验证（a）`ALLOC_BLOCKS` 或位图分配回退到 256 块上限时 BusyBox 写入判据变红；（b）`encode_record`/`decode_record` 位图宽度或 `RECORD_VERSION` 校验被绕过时宿主/自测变红。

## 四、实测验收结果与补记

### 4.1 交付与实测读数（全部在 WSL Ubuntu + KVM 完成；测试后比对 9 个代码文件 sha256 与 Windows 提交树完全一致）

| 项 | 改前（ADR-886 / `main` `f3965c8b`） | 改后（本片实测） |
|---|---|---|
| `AURORAAL` 记录版本 / 字节数 | v1 / 128 B（CRC 在偏移 124，64..124 保留，128..512 扇区 padding） | **v2 / 512 B**（整扇区占满，CRC32C 在偏移 **508**，288..508 共 220 B 保留区全零） |
| 位图宽度 / `CowAllocator` 上限 | 4×u64 = 256 块（`BLOCKS <= 256`） | **32×u64 = 2048 块**（`BLOCKS <= BITMAP_BLOCKS=2048`，小于 2048 的泛型参数照常可用） |
| 内核 `ALLOC_BLOCKS` | 128 | **2048**（`= host_aurorafs::alloc::BITMAP_BLOCKS`） |
| `mkfs` 产品镜像大小 | 4096 扇区（2 MiB） | **2048 扇区（1 MiB = 1,048,576 B）**，与位图可寻址 LBA 0..2047 完全重合 |
| `host-aurorafs` 宿主测试 | 191/191 | **194/194 PASS**（净增 3 条：替换原尾部 padding 测试为保留尾区非零测试，新增 v1 拒绝、`used>2048` 拒绝、跨旧 256 边界分配 605 块 + 记录编解码恢复后再分配 300 块不重叠与 2048 满容量往返） |
| 全仓宿主测试基线 `host_tests` | 1780 | **1783**（`docs/BASELINE.md` 与 `docs/baseline-snapshot.json` 经 `gen_baseline_snapshot.py --write` 同步） |
| Python `aurorafs_verify.py --self-test` / `aurorafs_image_verify.py` | 4 字位图 | 32 字位图 PASS；含 v1 头重算 CRC 拒绝、`used=2049` encode/decode 双向拒绝、保留区 300 字节非零拒绝、全扇区 4096 位翻转拒绝；mkfs 产物交叉校验 PASS |
| QEMU `aurorafs-rw`（KVM，默认 FAT 根） | PASS(33) | **PASS(33)**，ktests **222/222**，ELF sha256 `13116a238a0fedf1e8d50ffb132b63f6b084fcf7ad50cd9c8d173efd0881bbd4`；`t_aurorafs_exec_elf` 中 BusyBox 落盘 `data_lba=99`（604 载荷扇区位于 LBA 100..703，数据头在 LBA 99，占满到 LBA 703 跨越旧 256 上限），308,848 字节重新打开逐字节读回一致 |
| QEMU 默认档（KVM） | PASS(33) | **PASS(33)**，ktests **118/118** |
| `rootfstype=aurorafs`（删缓存 `aurora.img` 后 `AURORA_EXTRA_CMDLINE` 生效，KVM） | — | `root_aurora=true` 下 `t_aurorafs_exec_elf -> ok`（BusyBox 落盘与读回同样通过），`t_aurorafs_root_fstype` 亦 ok；整跑 FAIL(35) 仅为官方 `verify_aurora_root.py` `WHITELIST` 里的 **8 项**（7 个 `t_fs_open_*` + `t_vfs_ro_esp`），214/222 passed，**零新增失败用例** |
| 静态门禁 `aurora.py check` | 56/56 | **56/56（rc=0）**，`check-known-limitations-fresh` 与 `check-aurorafs-format` 均绿 |

### 4.2 宿主机第二仪器对账（独立 Python 解析 QEMU 写后的真实卷字节）

- 把 `aurorafs-rw` 跑完后的 `build/aurorafs.img` 原样取出（随后默认档跑不挂口 2、未改该文件），用独立 Python 脚本基于 `tools/aurorafs_verify.py` 解析：卷长恰为 2048 扇区；`select_transaction` 选中槽 B 第 28 代 root（`root_lba=716`）；B+ 树非墓碑叶值（跳过 `TOMBSTONE=0`）路径哈希全部与 key 匹配，找到 `/BBTEST.BIN`。
- 数据头 `payload_sectors=604`、CRC32C `verify_data_payload` 通过、`payload_bytes == inode.size_bytes == 308848`，载荷与 `kernel/fixtures/busybox.elf` **逐字节相等**；LBA 99..703 在选中分配器 32 字位图中全部置位，全卷 `used=718`（`popcount` 与 `used` 字段一致，且 `>256`）。

### 4.3 变异证红（全部先红、后从备份还原复绿；M1 还原后 ELF sha 与正向逐字节相同）

- **M1（内核分配器容量退回旧上限 256 块）**：把 `aurorafs.rs` `ALLOC_BLOCKS` 暂改为 `256`，QEMU `aurorafs-rw` 精确变红——串口打出 `aurorafs-exec: BusyBox write_file NoSpace`、`t_aurorafs_exec_elf -> failed`、`ktests: total=222 passed=221 failed=1`、`verdict: FAIL`，QEMU rc=**35**（`run-056.log`）。还原后重跑同一源码得到与正向完全相同的 ELF sha256 `13116a23…bbd4`，恢复 **PASS(33)**。
- **M2（Python 第二仪器 `decode_record` 的 `used` 上限放宽到 4096）**：`aurorafs_verify.py --self-test` 退出码 1，报 `AssertionError: used > 2048 accepted on decode`；还原后 PASS。
- **M3（Rust `encode_record` 的 `used` 上限检查禁用）**：`cargo test used_above_bitmap_blocks_is_rejected` 退出码 101（`left: Ok(())`, `right: Err(Used)`）精确红；还原后 `host-aurorafs` 194/194 PASS。

### 4.4 取证中发现的既有问题（本片未顺手改，移交后续切片）

1. **`write::execute` 写 manifest 的 `entry_count` 未继承旧值**（`crates/host-aurorafs/src/write.rs:297-300, 440`）：局部变量写成「覆盖=0、新建=1」，注释声称「由调用方从旧 manifest 继承（见下）」，但 `WriteManifest` 直接写入该 `0/1`，并未加旧 `entry_count`。实测 `rootfstype=aurorafs` 跑后 B+ 树有 11 个键（含墓碑）而 manifest `entry_count=1`。后果：`open`/`lookup` 不受影响（本片全部通过），但 `Namespace::scan` 的「计数 == `entry_count`」校验会误报 `entry_count` 不一致。`write_file`/`write_file_ex` 同步事务路径均受影响；`ns_apply`（`ns_*` 系列）显式传了 `manifest.entry_count`，不受此路径影响。建议另立小 ADR 修 `execute` 入参/继承逻辑并配宿主与 QEMU 回归。
2. **`fs-open,aurorafs-ro` 特性组合在基线 `f3965c8b` 上即编译失败**：在干净的 `git archive f3965c8b` 源码上独立复现同样的编译错误（`aurorafs.rs:1108` 无门控引用 `aurorafs-rw` 专属模块 `aurorafs_writebuf`，`aurora_store_rw` 在 `aurorafs-rw` 之外被 `aurora_store_rw(disk)` 于只读 `open` 路径调用、`NsError`/`NsOp` 等未按 `aurorafs-rw` 门控，共约 40–45 个编译错误）。这是 ADR-885 引入的既有回归，导致判定矩阵中「AuroraFS `/aurora` 只读产品闭环」行（`aurora.py` `do_run(["fs-open", "aurorafs-ro"])`）目前无法构建；本片未改只读档 cfg 门控（`aurorafs-rw` 与默认档的读路径 `open`/`read_chunk` 均已实测覆盖新 v2 记录格式）。裸 `aurorafs` / 裸 `aurorafs-ro` 编译不过同属上述既有门控问题，非本片变异。

### 4.5 未做与未验证

- 未重跑完整 130+ 行判定矩阵（含上述既有的 `fs-open,aurorafs-ro` 行阻断）；未跑 Miri、600 秒 fuzz、真实掉电/断电注入、VMware 与物理真机磁盘写入验证。
- 共享写缓存单文件 64 KiB 上限未抬（BusyBox 级大文件落盘目前经 `write_file`/`write_file_ex` 同步事务路径验证，未改用户态缓存写策略）；`fsync` 大对象路径同样受 64 KiB 缓存项约束。
- `mkfs` 预置卷仍只含 `/AURORA.TXT`（离线打包 BusyBox 进 `mkfs` 镜像未做；本片验证的是 mkfs 容量扩到 1 MiB 后内核在卷上写入并读回 BusyBox）。
- `ROOT` 下 `/sbin/init` boot 自启 PID1、`PT_INTERP`/`ET_DYN` 动态链接属后续 P2 切片，本片未做。
