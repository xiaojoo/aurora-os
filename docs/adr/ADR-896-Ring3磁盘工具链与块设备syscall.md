# ADR-896：Ring3 块设备 syscall 与磁盘安装工具链（ADR-895 S3.2）

状态：**已采纳并完成 S3.2 首片实现/验证**（2026-12-29；按 ADR-895 D6/D7 落地；共享 mkfs 纯库 + Ring3 `mkfs.aurora` / `parttool` / `aurora-install` + 122–125 号块设备 syscall + 探针/第二仪器；范围缺口见 §五）
关联：ADR-895（P3 裁决清单；D6 安装器形态、D7 共享纯库/二次确认/流式拷贝）、ADR-887（AuroraFS 2048 块格式）、ADR-281/297（双代根/格式）、ADR-882/883/884（AHCI/块源视图/ESP 与 `/w`）、ADR-895 S3.1（GPT 分区 AuroraFS 根冷启动）。

## 一、范围与结果

本片交付一条**可在 Ring3 从空白盘生成 GPT 分区 + AuroraFS 根 + ESP 负载**的闭环，并用内核 ktest 探针和宿主机 Python 第二仪器双向验证：

| 项 | 结果 |
|---|---|
| 共享纯库 `crates/aurorafs-mkfs` | `#![no_std] #![forbid(unsafe_code)]`；AuroraFS 12 扇区格式计划、GPT 保护 MBR/主备头/条目数组（流式就地填充）、CRC32C/FNV-1a、三域确认摘要、`SectorIo`/`FormatPlan`/`write_format` |
| 内核块设备 syscall | 122 `SYS_BLK_ENUM`、123 `SYS_BLK_READ`、124 `SYS_BLK_WRITE`、125 `SYS_BLK_FLUSH`（`kernel/src/sched/user.rs`，`blockdev` 隔离特性，默认关闭） |
| capability 边界 | 读要求 `CAP_DEV`；写/刷要求 `CAP_DEV|CAP_WRITE`；无权限统一 `-4`；仅 `CAP_DEV` 只能枚举+读，写/刷 `-4` |
| Ring3 工具 | `mkfs.aurora`、`parttool`、`aurora-install`（`user/aurora-tools`）经 dev_id 块句柄读写；默认 dry-run，`--confirm <16 位十六进制摘要>` 才写盘；`parttool`/`aurora-install` 写前做稀疏双文件 LBA 备份；ESP 负载分块流式拷贝 |
| 探针与 ktest | `user/installprobe` + `t_install_tools`（`kernel/src/ktests/storage/install.rs`）；mode1/2/3 真进程运行、读回标志、三份备份尺寸/内容、guest/dev-only 权限矩阵 |
| 宿主第二仪器 | `tools/verify_install_tool.py`：独立重算 GPT/保护 MBR/CRC32/CRC32C/FNV-1a/12 扇区 AuroraFS 格式/ESP payload/备份稀疏格式，整盘逐字节对账 + 日志锚点对账 + 自测变异证红 |
| 构建/QEMU | `python3 tools/aurora.py run --features blockdev --timeout 300` → `build/run-275456.log` **PASS**（`qemu_rc=33`，74.5s，ELF 37,206,368B sha256 `02ee883633eeb…`，ktests **221/221**，`t_install_tools -> ok`） |
| 静态门禁 | `aurora.py check` **56/56 全绿**（含 `check-assembly-fresh`、`check-unsafe`、`check-module-interfaces`、`check-sbom`、`check-sbom-formats`、`check-syzkaller-desc`、`check-doc-numbers`、`check-baseline-packages`） |
| 宿主单测 | `cargo test -p aurorafs-mkfs` **6 passed**；`gen_baseline_snapshot.py --check` 通过（host_tests=1790、workspace=59、checks=56） |

## 二、契约与实现细节

### 2.1 共享库 `crates/aurorafs-mkfs`（D7 裁决 A）

- 布局常量：`LBA_SB_A=0`、`LBA_SB_B=1`、`LBA_REC_A=2`、`LBA_REC_B=3`、`LBA_ROOT_B=4`、`LBA_ROOT_B_PAYLOAD=5`、`LBA_ROOT_A=6`、`LBA_ROOT_A_PAYLOAD=7`、`LBA_INODE_A=8`、`LBA_TREE_A=9`、`LBA_INODE_B=10`、`LBA_TREE_B=11`；`VOLUME_BLOCKS=2048`、`FORMAT_SECTORS=12`、`OCCUPIED_BLOCKS=12`。
- `format_plan(2048)` 产出固定 12 个 512B 扇区（双代 superblock/记录槽、两份数据头+manifest 载荷、两份 inode+B+ 树根），摘要 `fnv1a64` 为 `eb35329579fe091a`（宿主 CLI `host-format mkfs` 与 Python 第二仪器一致）。
- GPT 侧：保护性 MBR（类型 `0xEE`、LBA1 起、`disk-1` 扇区）、主/备 GPT 头（IEEE CRC32）、128×128B 条目数组（主 LBA2..33、备 LBA disk-33..disk-2），分区 1 ESP（类型 `C12A7328…`，seed=0x51 派生唯一 GUID）、分区 2 AuroraFS（Linux 数据 GUID `0FC63DAF…`，2048 块）；名称 UTF-16LE 固定 72B。
- 确认摘要：`token_mix(tag, serial, a, b) = FNV1a(tag + ":" + serial + ":" + a_le32 + b_le32)`；mkfs 为 `a=b=blocks`，part/install 为 `a=esp_sectors`、`b=root_sectors`；域分隔 `mkfs:`/`part:`/`install:`（文档注释已同步改准确）。
- 纯库不分配、无 unsafe；宿主 `host-format` 可分别生成 mkfs 镜像与 GPT 镜像，供宿主工具和第二仪器使用。

### 2.2 块设备 syscall 122–125（Ring3 到 AHCI 的受控边界）

- ABI：`SYS_BLK_ENUM=122`（cursor, buf, len -> 记录数/负错），`SYS_BLK_READ=123`（port, lba, buf, len），`SYS_BLK_WRITE=124`（port, lba, buf, len），`SYS_BLK_FLUSH=125`（port）。
- 枚举每条记录固定 64B，含 `port`、`present`、容量扇区数、识别序列号 20B（`ATA_IDENTIFY`/`DeviceId` 已在 `ahci.rs` 暴露）；每次最多 64 条，cursor 翻页。
- 权限：`blk_privileged(write)`——读需 `CAP_DEV`；写/刷需 `CAP_DEV|CAP_WRITE`；失败统一 `-4`。`user/runtime` 提供 4 个 safe 封装和 `BLK_RECORD_LEN=64`。
- 内核 `Cargo.toml` 的 `blockdev = ["handles","fs-open","fs-rw","quiet-ahci"]`：该隔离档要跑安装器整链，115200 串口逐次 AHCI 取证行会挤爆 2500 窗口输出预算，故把 `quiet-ahci` 并入该档；默认档与其它档的串口契约不变（本次实现从显式 `--features blockdev,quiet-ahci` 收敛为单特性 `--features blockdev`）。
- 已知警告：`quiet-ahci` 下 `ahci.rs` 若干取证变量未使用（编译警告，不阻断；未在本片改驱动语义）。

### 2.3 Ring3 工具与备份（D6/D7）

- `mkfs.aurora`：参数 `--lba <LBA>`/`--part <n>` 选目标，默认 dry-run 打印计划+序列号摘要；`--confirm <16hex>` 才写 12 扇区并 `flush`；写前备份根区前 12 扇区到 `/w/MKFSBAK.BIN` + `/w/MKFSBAK.DAT`（失败即拒写）。
- `parttool`：`list` 只读列出块设备/分区（仅 dry-run 路径做 GPT 全表扫描；`has_gpt` 只读 LBA1 判签名，记录枚举按页提前停）；`write` 生成 GPT（seed `0x32` 用于分区阶段，`--confirm` 摘要绑定 `part:` 域），写前备份 GPT 头尾 67 扇区到 `/w/GPTBAK.BIN`+`.DAT`。
- `aurora-install`：dry-run 展示现有分区（`has_gpt` + `list_partition_records`），`--erase` 显式清空语义，要求目标 `--confirm <install: 摘要>`；写盘前依次备份 GPT（seed 0x32 GPT）→根区前 12 扇区→ESP 前 12 扇区，任一失败拒写；随后写 GPT（seed `0x51`）并 flush →写 AuroraFS 格式并 flush→流式拷贝 1024B ESP 负载（探针配方 `AURESP32` + `(i*7+0x3a)&0xff`）并最终 flush。
- 稀疏双文件 LBA 备份格式 `AURBAK01`：512B 头（offset 8 `seg_count`、12 `flags`、16/24 段 0 起/数、32/40 段 1、48 `total_sectors`、52 `nonzero_count`、56..120 64B 位图，小端位序）+ `.DAT` 仅存非零扇区原文；全零扇区省略。`BAK_MAX_SECTORS=512`；GPT 两段 `[(0,34),(disk-33,33)]`、根/ESP/MKFS 单段 12 扇区。此格式避免 FAT 追加链逐次取证导致的串口超时，头部 512B 文件保留原路径常量。
- 二次确认：错误摘要/无 `--erase`/全零拒绝路径均不写盘；三工具返回码、标志位 `0x7f` 与最终盘面在探针中核对。

### 2.4 探针与 ktest（`t_install_tools`）

- mode1（guest 新进程无 `CAP_DEV`）：枚举/读/写/刷均 `-4`；mode2（仅 `CAP_DEV`）：枚举+读 `0`，写/刷 `-4`，枚举 4 条；mode3（带 `CAP_WRITE` 的完整安装流程）：串行跑 `list`+dry-run、`parttool` 错确认拒写、`parttool` 正确写 GPT、`mkfs.aurora` dry/错确认/正确写根、`aurora-install` 错确认/无 erase 拒写/正确安装，再读回分区/标志/备份文件与大小。
- 结果（`build/run-275456.log`）：mode1/2/3 `等完=true 读完=true done=true status=0 回收=true`；`根流程=true dev=3/32768 令牌=true(fb6f4a531988b714,db45f750eb70da46,2f9fb022370f472a) 返回码=true 屏蔽=true 盘面=true 备份=true serial=(0054475432335541,0000000000000000)`；读回 `rc list=0 part=0/3/0 mkfs=0/3/0 inst=0/3/3/0 标志=0x7f GPT=1/1 root=1 ESP=1 备份=3072/6656/512/512`；`判据 根流程=true guest拒=true dev只读=true ⇒ true`；`t_install_tools -> ok`（stack used=19488/262144）。

### 2.5 宿主第二仪器（`tools/verify_install_tool.py`）

独立 Python 实现（不 import Rust 共享库）：
- CRC32（zlib IEEE）与按位 CRC32C；`derive_guid(seed,salt)`；`make_gpt_sectors()` 装配主/备 GPT 与条目数组 CRC；`make_format_sectors()` 重算 12 扇区 AuroraFS 格式（验证 Python 自身摘要 `eb35329579fe091a`）；三个域令牌重算。
- 校验最终 `build/install-target.img` 整盘 16MiB 逐字节等于期望：seed `0x51` GPT（保护 MBR/主备头/条目 CRC/GUID/名字/未用条目零）+ 根区 12 扇区格式 + LBA2048 起 1024B ESP payload + 其余全零（证明 OVMF 未改动非引导目标盘）。
- 校验 `build/fat32-rw.img` `/w` 下 8 个备份文件：头魔数/段表/位图/nonzero/保留区与 `.DAT` 重建内容。期望：`GPTBAK` = seed `0x32` GPT 头尾 67 扇区中 5 非零（3072B）；`ROOTBAK` = 新格式 12 扇区（6656B）；`ESPBAK`/`MKFSBAK` = 全零（各 512B）；`ESP.IMG` = 1024B payload。
- 校验日志锚点：mode1/2/3、判据、guest/dev 权限矩阵、三令牌、serial 槽位、备份尺寸、`dev=3/32768`、`枚举=4`、`t_install_tools -> ok`、无 FAIL/根流程 false。
- 自测变异（全部判红）：日志 token 改字符、盘面 GPT 头/根格式/ESP/零区各翻 1 字节、备份 `.DAT`/头各翻 1 字节。对 `run-275456.log` + 对应镜像运行：`log=True target=True fat=True self-test mutants all red=True SUMMARY: PASS`。

## 三、门禁/登记变化

- 新增 4 个 `pub const SYS_*` ⇒ `SYS_*` 计数 111→115（`docs/design/AUI方案...` 与 syzkaller 号表 `tools/syzkaller/aurora_numbers.txt` 重新生成）。
- 模块环内引用登记增长（ADR-896）：`sched->arch` 583→598、`sched->driver` 40→50、`sched->security` 22→25（blockdev 4 个入口的 TrapFrame、ahci 调用、CAP_DEV/CAP_WRITE 判据引用）。
- unsafe 白名单/清点：`user/runtime` U5 66→70（122–125 调用块）；新模块 `user/aurora-tools/bin/{mkfs_aurora,parttool,aurora_install}` 各 U5=2（SI 页 console/argv）；`user/installprobe` U5=2（`.slots` volatile）；新增 `crate.aurora-user-aurora-tools` / `crate.aurora-user-installprobe` 条目（8 项安全论证）；census 总计 725→737、U5 253→265。
- `check-baseline-packages` 修正一处量具缺口：`src/bin/*.rs` 也按 `no_std`/`panic_handler` 判断不可宿主测试（否则把三个 no_std 工具的包头误判为应进 PACKAGES）；`gen_baseline_snapshot.py` PACKAGES 加 `aurorafs-mkfs`（6 条测试），host_tests 1784→1790、workspace_members 56→59，`docs/BASELINE.md`/`docs/baseline-snapshot.json` 同步。
- SBOM/标准格式重生成（新增 `aurorafs-mkfs`/`aurora-user-aurora-tools`/`aurora-user-installprobe`；107 包 = 59 工作区 + 48 外部；`aurorafs-mkfs` 补 `license = "MIT"` 与 `[lints] workspace = true`）；`sbom.spdx.json`/`sbom.cdx.json` 与 `sbom.json` 一致。
- 构建脚本/门禁：`tools/aurora.py` 恢复 CRLF；新增 `tools/verify_install_tool.py`（LF）；未修改 `tools/make_fat32_mem.py`。

## 四、验证读数与复现

1. `cargo test -p aurorafs-mkfs`：6 passed（`crc32c_known_vector`、格式确定性/自洽、host-aurorafs 解码、令牌往返/域分隔等）。
2. `python3 tools/aurora.py run --features blockdev --timeout 300`：`build/run-275456.log`，**判定=PASS**、`qemu_rc=33`、74.5s；`ktests: total=221 passed=221 failed=0 table_invalid=false`；`t_install_tools -> ok`；其余既有 ktest 无回归。此前显式 `blockdev,quiet-ahci` 的 `run-275454.log` 同判据 PASS（77.6s），并入特性后单特性复跑一致。
3. `python3 tools/verify_install_tool.py --log build/run-275456.log --target build/install-target.img --fat build/fat32-rw.img`：`SUMMARY: PASS`（输出含 `log=True target=True fat=True self-test mutants all red: True`、`format_digest=eb35329579fe091a`）。
4. `PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python3 tools/aurora.py check`：**56/56 全绿**（含本片新增 ADR-896、unsafe/模块/SBOM/基线/syzkaller 对账）。
5. 冷启动/默认回归：`blockdev` 档 QEMU 启动到 shell、ktests 221/221 全过；`check-kernel-build`/`check-assembly-fresh` 绿。完整 129 行判定表整链、Miri、fuzz、真机未在本片重跑。

## 五、未做 / 未验证（如实记账）

- **D6 安装器完整形态未走完**：本片只做 `--erase` 清空语义，未实现「保留已有分区」分支；未执行 rootfs 骨架拷贝、临时挂载目标根、组装引导文件到 ESP（当前只写入 1024B 探针 ESP 负载，不写 BOOTX64.EFI/Limine/内核），也未做系统内重启提示/触发。`aurora-install` 是“可验证分区+格式化+ESP 流式写入”的首片，不是可引导安装介质。
- **备份**：只备份 GPT 头尾与根/ESP/MKFS 前 12 扇区，未做整盘全量备份；没有自动恢复工具（`.DAT`+头位图可手工重建）。备份落在 `/w` FAT 卷，尚未做掉电中断注入。
- **块设备 syscall**：仅覆盖 AHCI 端口（`ahci.rs` 的 identify/读写/flush），未接 virtio-blk/NVMe 的 ring3 枚举；`blockdev` 档默认关闭（特性隔离）；`quiet-ahci` 下 ahci 取证变量未使用警告未清。
- **S3.3 `.aurpkg` + COW 回滚** 未做；P2 S2.5c 真实 musl 端到端仍阻塞于 `MAX_OWNED` 资源袋子 ADR（未动）；真实硬件/真实掉电/更新中断/整盘备份未验证。
- `aurora.py check` 56 道门禁是仓库当前计数（非历史 57 快照）；完整矩阵 129 行整链未重跑，按 AGENTS 本轮只记已验证子集。

## 六、变更文件（显式清单，提交时同步）

- 新：`crates/aurorafs-mkfs/{Cargo.toml,src/lib.rs,src/gpt.rs,src/bin/host-format.rs}`、`tools/verify_install_tool.py`、本 ADR。
- 内核：`kernel/Cargo.toml`、`kernel/src/driver/ahci.rs`、`kernel/src/sched/user.rs`、`kernel/src/ktests/{common.rs,storage/mod.rs,storage/install.rs}`。
- 用户态：`user/runtime/src/lib.rs`、`user/aurora-tools/{Cargo.toml,src/{lib.rs,args.rs,out.rs,block.rs,parttool.rs,mkfs_tool.rs,install.rs,bin/{mkfs_aurora.rs,parttool.rs,aurora_install.rs}}}`、`user/installprobe/{Cargo.toml,src/main.rs}`。
- 夹具：`kernel/fixtures/` 新增 `mkfs.aurora.elf`/`parttool.elf`/`aurora-install.elf`/`installprobe.elf`；因 `user/runtime` 新增 4 个 syscall 调用块，标准工具链重建并同提交 15 个受影响既有夹具（`probe/sseprobe/sseprobeb/mlprobe/mlprobeb/shell/fileprobe/execprobe/syncprobe/sdkdemo/heapprobe/init/svcprobe/sigprobe/auicalc.elf`），全部过 `check-assembly-fresh`。
- 工具/登记：`tools/aurora.py`、`tools/gen_baseline_snapshot.py`、`tools/syzkaller/aurora_numbers.txt`、`docs/{BASELINE.md,baseline-snapshot.json,KNOWN-LIMITATIONS.md}`、`docs/architecture/{crates.toml,module-interfaces.toml}`、`docs/security/{unsafe-whitelist.toml,unsafe-census.md}`、`docs/release/{sbom.json,sbom.spdx.json,sbom.cdx.json}`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`、`docs/adr/{ADR-896-*.md,INDEX.md}`、`BACKLOG.md`。

> AI生成