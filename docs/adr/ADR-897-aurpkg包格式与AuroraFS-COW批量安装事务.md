# ADR-897：`.aurpkg` v1 包格式与 AuroraFS COW 批量安装事务（ADR-895 S3.3 首片）

状态：**已采纳并验证首片**（2026-12-29；接 ADR-895 S3.3。`.aurpkg` v1 固定格式解析/验签、AuroraFS COW 批量安装与失败回滚、宿主 Python 第二仪器、真盘 ktest 已落地；Ring3 `aurora-store`/`aui-store` 对接、mode 落盘、生产 TUF 锚点与真实掉电未做，见 §六）
关联：ADR-895（P3 裁决 D4/D5/D8/D9）、ADR-281/287/288/289/303（A/B 双槽、单扇区/多扇区数据事务、`AURORAD` 数据头）、ADR-297（AuroraFS B+ 树/inode/根清单）、ADR-896（S3.2 块设备工具链与 `mkfs`/`parttool`）、ADR-011（签名更新链）。

## 一、本片范围（Slice S3.3-a）

本片先把「包的字节真相 + 在 AuroraFS 上一次性 COW 安装」做成可独立验证的闭环：

1. 新 `no_std` crate `crates/aurorafs-pkg`：`.aurpkg` v1 固定头、清单、无压缩 payload、Lamport 签名段的解析与验签；不新增任何 `unsafe`（`#![forbid(unsafe_code)]`），不引入解压库、不新增 syscall、不改锁序。
2. `crates/host-aurorafs/src/write.rs`：新增 `execute_install` 批量 COW 事务（11 步，一次根发布），失败时旧根/旧分配器/旧快照保持原样；`install_tests` 7 条宿主测试。
3. 真盘 ktest `t_store_install`（`aurorafs-store` 特性，默认关）：在 AHCI 口 3 的 16 MiB 目标盘根分区（LBA 6144..=8191）上格式化新卷、装入 `store-demo.aurpkg`、再做带故障注入的 `/upgrade` 批次并从旧根恢复重试。
4. 两个独立宿主工具：`tools/aurora_pkg.py`（独立 Python 包实现：build/verify/self-test）与 `tools/verify_store.py`（独立 Python 盘面第二仪器，直读目标盘 + 日志对账 + 5 个变异自测）。
5. 仓库夹具 `kernel/fixtures/store-demo.aurpkg`（42,602 字节，`store-demo` 包，6 个条目，其中 `hello.elf` 来自 `kernel/fixtures/hello.elf`）。

## 二、`.aurpkg` v1 格式契约

### 2.1 固定布局与上限

| 段 | 大小/偏移 | 字段 |
|---|---|---|
| 头 | 128B（偏移 0） | magic `AURPKG01`(8)、version u16=1(8)、header_bytes u16=128(10)、flags u32=0(12)、name_len u16=16 + name[32](20..52)、release u64=1(52)、entry_count u64(56)、manifest_bytes u64(60)、payload_bytes u64(64)、reserved0 u32=0(68)、total_bytes u64(72)、reserved1 44B=0(80..124)、header_crc32c(124..128) |
| 清单 | `N × 176B`（偏移 128） | path_len u16=0、data_len u32=4、kind u32=8（File=1/Dir=2）、mode u32=12（仅 0/1）、sha256 32B=16..48、path 固定 128B=48..176（尾补零） |
| payload | `payload_bytes` | 按清单顺序连续拼接；无压缩、无符号链接、无空文件 |
| 签名段 | 24,584B | `AURASIG1`(8) + Lamport 公钥 `PK_BYTES=16384` + Lamport 签名 `SIG_BYTES=8192` |

- 上限：条目数 `MAX_ENTRIES=16`；单文件 `MAX_FILE_BYTES=1 MiB`；整包 `MAX_PACKAGE_BYTES=8 MiB`；路径≤127 ASCII 字节。
- 签名消息：`AURPKG01-SIG || SHA-256(header || manifest || payload)`；信任锚由调用方传入，不随包携带。`TEST_ANCHOR` 是 dev seed `[0x53; 32]` 推导的测试锚点（hex `fb1b8bd1…1827`），**不是生产密钥**。
- 解析顺序：总长/payload/清单长度 → 头 CRC32C 与保留位 → 名称/版本/条目数 → 路径安全 → 重复路径与父目录先于子项 → 每项 kind/mode/长度/数据 SHA-256 → 数据区精确边界（无尾随/空洞） → Lamport 验签。**验签前不做任何目标盘写操作。**

### 2.2 路径安全（D8 落地细化）

D8 要求「拒绝逃逸、重复路径、符号链接」。AuroraFS 命名空间是单一根树，因此包内路径采用绝对根路径 `/...`（与 `Namespace` 现有 API 同形），但拒绝任何逃逸形态：必须以 `/` 开头且非 `/` 本身、长度≤127、每段仅 `A-Za-z0-9._-`、段非空且非 `.`/`..`、无尾随 `/`、路径字段严格零补齐；同时批内重复路径拒绝、父目录必须在批内先以 Dir 出现或旧树已有 Dir、目标已存在（非墓碑）返回 `AlreadyExists` 不覆盖。包格式没有符号链接 kind。

### 2.3 单测与变异

- `cargo test -p aurorafs-pkg --offline`：**10/10 passed**（夹具解析、错误锚点、篡改数据、`../` 路径/遍历形态、坏签名、重复路径、缺父目录、头 CRC/长度/保留位、路径校验）。
- `python3 tools/aurora_pkg.py self-test`：6 个变异全部精确红：`bad_signature→signature`、`traversal_path→path`、`tampered_data→digest`、`bad_header_crc→header_crc`、`duplicate_path→duplicate`、`missing_parent→parent`；输出 `SUMMARY: PASS self-test=6`。
- 夹具生成：`python3 tools/aurora_pkg.py build` 可复现 `kernel/fixtures/store-demo.aurpkg`（42,602 字节；整文件 sha256 `1e8cf384e532…e9cd`；包签名摘要 `83718f5898cb…ccfa`）。

## 三、AuroraFS COW 批量安装事务

`host_aurorafs::write::execute_install` 固定 11 步（`InstallStep`/`INSTALL_STEPS`）：

1. `Validate`（零写盘）：条目数 1..=16；路径过 `split_parent`/`validate_path` 且非 `/`；File 非空且≤`MAX_OBJECT_BYTES=1 MiB`、mode 只允许 0/1；Dir 数据为空且 mode=0；批内重复拒绝；父目录批内先出现为 Dir 或旧树已存在为 Dir；目标已存在（非墓碑）拒绝覆盖。
2. `AllocData`：按文件 `1 头 + ceil(len/512)` 的总块数一次 `allocate_run`；以 `record_for_publish().generation` 固定数据头世代（目录批次保持 0）。
3. `WriteData`：逐文件写 `AURORAD` 头与分扇区 payload（栈上 512B 缓冲，不按文件开大数组）。
4. `AllocInodes`：所有 inode 一次连续分配。
5. `WriteInodes`：编码 `AURORAI`；File 指向数据对象，Dir `data_lba=0,size=0`。
6. `InsertTree`：一次打开/新建 COW B+ 树批量插入；新键递增 `entry_count`，墓碑键不计增。
7. `AllocManifest`：两扇区（数据头 + `AURORAN` 根清单）。
8. `WriteManifest`：仅编码，不发布。
9. `FlushBeforePublish`。
10. `PublishRoot`：**唯一可见性切换点**，向对面槽 `publish_data_object_transaction` 发布（数据批次 record.generation=pinned_generation；操作只改对面槽的新代，旧槽字节与旧对象不动）。
11. `FlushAfterPublish`。

宿主 `install_tests` **7 条**：步骤顺序；单次发布/旧代保留/读回；写盘中途失败保留旧根并重启重试成功；发布前 flush 失败保留旧根；校验失败零写盘/拒绝覆盖；仅目录批次世代；inode 路径精确。`cargo test -p host-aurorafs --offline`：**202 passed / 0 failed**。

**已知限制（如实记录）**：AuroraFS v1 `InodeRecord` 没有 mode 字段，`InstallEntry.mode` 只做 0/1 校验，**可执行位不落盘**；执行权限仍由既有签名/exec 闸决定，不因包 mode 放宽。

## 四、真盘 ktest 与第二仪器

### 4.1 真盘 ktest `t_store_install`

- 特性：`kernel/Cargo.toml` 新增 `aurorafs-store = ["dep:host-aurorafs", "dep:aurorafs-pkg", "dep:aurorafs-mkfs"]`（**不**依赖 `blockdev`，避免把 S3.2 的 `t_install_tools` 挂进本档并互相污染目标盘）；`tools/aurora.py` 的 `BLOCKDEV_FEATURES` 包含 `{"blockdev","aurorafs-store"}`，QEMU 仍按固定 AHCI 口 3 挂 16 MiB 空目标盘。
- `kernel/src/ktests/storage/store.rs` 自足：`write_format(2048)` 格式化 LBA 6144..=8191；解析 `store-demo.aurpkg`（`TEST_ANCHOR`），`execute_install` 一次装入 6 条目；校验新 superblock/槽/根世代、`Namespace::mount` 全条目、数据头世代、逐扇区 payload，并核验旧槽字节与旧快照不可见新包。
- 随后安装 `/upgrade` 与 `/upgrade/note.txt`，`FaultStore` 在第 3 次写前注入 `FaultError::Injected`；从真盘 `read_transaction` 验证旧根/旧分配器不变、`/upgrade` 不可见；从旧根恢复 allocator/manifest 后重试成功。
- 实测 `python3 tools/aurora.py run --features aurorafs-store --timeout 300` → `build/run-275458.log`：`判定=PASS qemu_rc=33`，ELF 27,414,856 字节 sha256 `679c2febc738…6ae5`，`ktests: total=119 passed=119 failed=0 table_invalid=false`，`t_store_install -> ok`；串口关键读数：
  - `pkg bytes=42602 entries=6 data_blocks=36`
  - `首次安装 steps=11 entries=6 data_blocks=36 txn_ok=true old_kept=true readback=true gen=2->3 root_gen=3 slot=B->A`
  - `故障注入 failed=true fail_kept_old=true 中断批次不可见=true`
  - `重启重试 retry_ok=true final_ok=true final_gen=4 final_root_gen=4 slot=B`
  - `判据 ... ⇒ true`、`store-install: PASS`

### 4.2 宿主第二仪器 `tools/verify_store.py`

不调用 Rust 共享库，纯 Python 独立重算 CRC32C、FNV-1a、超级块/分配器/数据头/根清单/inode/B+ 树节点，解析 `build/install-target.img` 根分区（LBA 6144 起），对账：
- 双槽：槽 A=gen3（root_lba 60、used 62），槽 B=gen4（root_lba 68、used 70），最终选 B；分配器世代与根世代相等、位图单调（旧位不清除），额外 8 块全部已引用；所有引用块都在分配器位图内。
- 旧代 gen3 7 条目＝`/`＋6 个包条目；最终 gen4 9 条目＝旧代＋`/upgrade`＋`/upgrade/note.txt`（内容 `rollback-me`，数据头 gen4）；gen3 不含 `/upgrade`。
- 6 个包条目与 `tools/aurora_pkg.py` 独立解析的夹具条目逐字节/种类/长度对账；`hello.elf` 等于 `kernel/fixtures/hello.elf`；包条目在 gen4 的 inode LBA 与文件数据 LBA 和 gen3 完全相同（COW 共享，不重写旧对象）；包数据头世代为 3。
- 日志锚点全部匹配且 `ktests` 总结 failed=0、无 `[FAIL]`。
- 实测输出：`SUMMARY: PASS slot_a=gen3/lba60/used62 slot_b=gen4/lba68/used70 entries=gen3:7/gen4:9 extra_blocks=8 pkg_sha256=1e8cf…e9cd`；`--self-test` 5 个变异全红（hello payload、slot A 头、根清单、分配器记录、日志锚点）输出 `self-test: 5/5 mutants red`、`SUMMARY: PASS self-test`。

`t_store_install` 目标盘只格式化根分区、不重跑 S3.2 的 GPT/ESP 安装流程；对 `t_install_tools` 的隔离验证仍由 `--features blockdev` 单独档承担（S3.2 `run-275456.log` PASS）。

## 五、门禁、文档与基线登记

- `docs/architecture/crates.toml`：登记 `aurorafs-pkg`；`docs/architecture/capacity-baseline.toml`：登记 `MAX_INSTALL_ENTRIES=16`（is_tradeoff，与 `aurorafs-pkg::MAX_ENTRIES` 对齐）。
- `tools/gen_baseline_snapshot.py`：`PACKAGES` 增 `aurorafs-pkg`；`docs/BASELINE.md` 宿主测试 **1807**、包清单 **40**；基线快照 workspace_members=60、host_tests=1807。
- `docs/release/sbom.json` / `sbom.spdx.json` / `sbom.cdx.json` 重新生成（108 个包，workspace 60）。`aurora.py release` 重新构建并刷新 SBOM（未另行宣称两次构建同 sha）。
- `check` **56/56 全绿**（含 check-unsafe/check-crates/check-capacity-baseline/check-baseline-packages/check-sbom/check-doc-numbers）。`unsafe` 总数未新增（新 crate 0 处）。

## 六、未做 / 未验证（不得宣称 S3.3 或 P3 已全部完成）

- **Ring3 产品面未做**：没有 `aurora-store` 用户 CLI，没有 `aui-store` broker 对接，没有 **安装后立即执行新 CLI** 的端到端（也尚无 Ring3 编译器/打包器生成 `.aurpkg`）；本片只做库级解析/验签＋宿主/ktest 盘事务，不改变默认启动路径。
- **mode 不落盘**：AuroraFS v1 inode 无 mode 字段，包 mode 只校验不持久化。
- **签名信任锚未生产化**：`TEST_ANCHOR` 只供夹具/自测；Lamport 一次性 seed 的生产保管/防重放、TUF 四角色链与轮换、真实安装器拒绝坏签名包的门禁均未接入（沿用 detect-only/外置锚点；生产钥匙 blocked-external）。
- **v1 包功能有限**：无压缩、依赖列表/SAT、版本比较/覆盖升级、多包事务、卸载、符号链接；批安装拒绝已存在目标（不覆盖）。
- **回滚边界**：仅覆盖宿主 `FaultStore` 注入写失败与发布前 flush 失败；未做真实掉电/断电注入、未验证真实硬件缓存；未验证通过内核 VFS 挂载路径在重启后读回安装内容（ktest 用 `Namespace` 与 `read_transaction` 直读盘）。
- **未验证项**：Miri/fuzz 未在本片重跑；完整判定表/全矩阵未重跑；真机/VMware 未跑。S3.2 安装器仍非完整可引导介质，S2.5c 仍阻塞于 `MAX_OWNED` 资源袋子 ADR。