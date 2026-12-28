# ADR-890：/proc 与 /dev 合成命名空间首片（S2.1）

状态：已采纳并验证（2026-12-28，使用者裁决「开工」后起草并实施；WSL KVM 实测补记见文末）
关联：ADR-886（S2.1 延后裁决与 S2.2 mount 设计输入）、ADR-889（P2 出口判据已达成）、ADR-114（静态挂载表）、ADR-108（StatV1/DirentV1 记录布局）、ADR-829（taskmon 环外叶模块先例）、ADR-157（sysinfo::VERSION 唯一来源）、ADR-044（环内棘轮与 SCC 基线）、ADR-298（特性隔离避免链接布局回归）

## 一、背景与裁决

ADR-889 已打通 P2 出口判据（真实磁盘 AuroraFS 根自启 `/sbin/init`）。按 ADR-886 的切片编号，下一片是 S2.1（`/proc`、`/dev`）；S2.2（mount syscall + 挂载表）需要新 syscall 号，按 AGENTS.md 须先裁决，不在本片。使用者 2026-12-28 裁决开工，本片为 S2.1 首片。

本片裁决（实施前定死）：

1. **范围**：`/proc` 三个只读合成文件（`version`、`uptime`、`meminfo`）+ `/dev` 三个字符设备（`null`、`zero`、`console`）+ 两个目录的 readdir。**`/proc/processes` 与 per-pid 目录延后到 S2.1b**：它需要 `sched::proc` 依赖，而 `sched -> capability -> proc_dev -> sched` 会形成新 SCC（见 §二），须另立 hook 设计并裁决。
2. **特性隔离**：新特性 `proc-dev = ["fs-open"]`，默认关（ADR-298 先例）。默认档与既有判定档的构建产物、串口契约逐字节不变；毕业进默认档是后续独立裁决。
3. **stat size 恒 0**：Linux procfs/devfs 约定（动态文件无确定大小），调用方读到 EOF 为止。`/proc/version` 等静态内容也按 0 报，与 Linux 同形。
4. **`/dev/console`**：写 → `serial::write_bytes_sid(0, …)`（会话 0 串口）；读 → EOF。**不偷 21 号控制台输入**（shell/交互档的输入源），偏差记录在案，读语义留给后续片。
5. **dup 是值拷贝**（独立游标，不共享偏移）：合成对象无外部本体，走 dup 的通用值拷贝路径。与 POSIX open-file-description 共享偏移语义的偏差记录在案。
6. **零新增 syscall 号、零新增锁、零新增 unsafe、零堆分配**：复用 22/10/25/26/23/24 既有分派；文本全部按需生成进固定栈缓冲（≤128 B）。

## 二、模块形状与依赖边（本片最重要的架构决策）

**`proc_dev` 是顶层环外叶模块**（`kernel/src/proc_dev.rs`，taskmon 先例）：

- 出边只到 `memory`（mm/sysinfo）、`time`（clock）、`diagnostics`（serial）。
- 入边只来自 `capability`（handle 的读/写票）与 `sched`（user 22 号的 grant 解析）。
- **storage 零新增出边**：`fs_open` 只加挂载表项、`MountBackend::Synthetic` 与携带路径的 `Opened/OpenedNode::Synth` 变体；节点解析发生在 capability/sched 层。`fs_open` 的 synth 分支用字面量 0/1 推导 ns（与 `proc_dev::NS_PROC/NS_DEV` 两份声明，ktest 经真实 syscall 读回对账）。

为什么不能反过来：登记表实测 `storage -> sched` 与 `sched -> capability` 都是既有边。若 `storage -> proc_dev` 且 `proc_dev -> diagnostics/memory`，则 `proc_dev` 经 `diagnostics/memory -> … -> storage` 并入环 A；若 `proc_dev -> sched`，则 `sched -> capability -> proc_dev -> sched` 成三元环。两种都改 `[baseline].known_scc`（ADR-044 只许环变瘦）。本形状下 `proc_dev` 是单点，**SCC 与环内棘轮零变化**。`/proc/processes` 正是踩了第二条才延后。

## 三、契约与边界

### 3.1 节点表（proc_dev）

| ns | 路径 | node | 读 | 写 |
|---|---|---|---|---|
| 0 | `/proc`（目录） | 0 | IsDir | BadFlags（目录写） |
| 0 | `/proc/version` | 1 | `AuroraOS <VERSION> x86_64\n` | 挂载闸拒（-15） |
| 0 | `/proc/uptime` | 2 | `<sec>.<6位小数>\n`；未标定 `-1\n` | 同上 |
| 0 | `/proc/meminfo` | 3 | MemTotal/MemFree/MemUsed（kB，右对齐宽 12）+ PageSize（B），格式同 cmd_meminfo | 同上 |
| 1 | `/dev`（目录） | 4 | IsDir | BadFlags |
| 1 | `/dev/null` | 5 | EOF（0） | 全消费，返回 len |
| 1 | `/dev/zero` | 6 | 填零，返回 dst.len | 全消费 |
| 1 | `/dev/console` | 7 | EOF（本片不偷输入） | serial 会话 0 |

- `lookup(ns, sub)` 精确匹配（`/` 归一为目录）；未知 → None → 22 号回 `E_NOT_FOUND`。
- 目录孩子顺序固定：proc = version/uptime/meminfo；dev = null/zero/console。`dir_next(node, skipped)` 按序推进。
- 文本生成：`meminfo` 的 kB = pages×PAGE/1024，数字右对齐宽 12 空格填充（与 `Em::uw` 同形）；`uptime` 小数部分零填充 6 位（与 `Em::u0` 同形）。读路径按 pos 窗口切片，单次生成 ≤128 B 栈缓冲。

### 3.2 挂载与写闸

- `MOUNTS` 五个 cfg 变体各加两条（cfg proc-dev）：`/proc` writable:false、`/dev` writable:true，port=0（合成后端不发块 IO）。
- `/proc` 写意图在挂载闸拒（`BadFlags` → -15，与 FAT 只读根同形）。`/dev` 写意图过挂载闸后由 `grant_synth` 按节点拒：目录 → `BadFlags`，非可写节点 → `Denied`。
- 只读打开（flags=0）只授 `RIGHT_READ`；对其写 → `check()` 拒 `Denied`（与 FAT/Aurora 同一条）。
- `*at`（105–108）经 `aurora_sub_of_vfs_path` 的后端过滤自动回 `Unsupported`（-15），无需新代码。
- 23 号 `sys_file_write`/`file_write_h`/分派臂与 `begin_write`/`write_chunk` 的 cfg 闸扩 `proc-dev`（既有 fs-rw/aurorafs-rw 语义不变）。

### 3.3 句柄与票（capability）

- `ObjRef::SynthFile { node: u8, pos: u64 }` / `SynthDir { node: u8, skipped: u16 }`：纯 Copy 值，无 share 格、无 VfsNode。close/release/flatten 走既有默认臂；dup 走值拷贝路径。
- `ReadTicketKind::Synth { node, pos }`（读）/ `SynthWrite { node }`（写）：`read_chunk`/`write_chunk` 忽略 disk 参数，调 `proc_dev::read/write`；`finish` 读票写回 pos，写票无游标。
- seek：`SeekCursor::Synth`，无盘 IO；`sys_file_seek` 的 size=0 上界使可达位置只有 0（与 Linux procfs 同形）。
- StatV1/DirentV1 记录在 handle 层编码（布局常量取自 fs_open，单一来源）：`SYNTH_BACKEND_FLAG = 0x40`（区别于 Aurora 0x80），置 b[12] 与 b[43]；目录 kind=ROOT(3)、文件 kind=FILE(1)；size 恒 0；dirent 短名即全名（全 ≤12 字节），长名区空（同 Aurora basename 填法）。

## 四、测试与变异计划

- ktest `t_proc_dev_ns`（`ktests/storage/proc_dev.rs`，cfg proc-dev）：真实分派表打 22/10/25/26/23/24/105，七组判据（version 逐字节、uptime 格式、meminfo 算术与活计数一致、两目录 readdir 名单与 EOF、三设备读写语义含 console 串口见证行、六条负样本拒绝码、seek-0 重读）。判据并进返回值（第 56 道门禁）。
- 证据行：`proc-dev-ns: ver=… up=… mem=… dirs=… dev=… ro=… total=… free=… page=… us=… vhash=… mhash=… ⇒ …`，hash 为读回字节的 FNV-1a 64。
- 宿主机第二台仪器 `check_proc_dev_ns`：ktest 点名 + 从 `kernel/src/memory/sysinfo.rs` 独立读 VERSION 重算 version 文本、从证据行计数独立重算 meminfo 文本（Python 独立实现同一格式），FNV 对账；console 见证行必须在串口。
- 判定表新行「ADR-890 proc/dev合成命名空间」：`do_run(["proc-dev"])` 自己那一跑的三元组，期望 PASS(33)。
- 变异证红（各还原后复绿）：
  - M1：`/dev/zero` 读填 0xAA → dev 格红；
  - M2：`/proc` 挂载表项 writable:true → 写打开不再被拒，ro 格红；
  - M3：meminfo 的 MemUsed 改成 free → 算术格红且宿主 mhash 不符。
- 零回归：默认档、fs-open、aurorafs-rw 各单跑一遍（本片动了 fs_open/handle/user 的共享文件）。

## 五、明确未做 / 未验证

- `/proc/processes`、per-pid 目录（S2.1b，需 hook 设计裁决）；`/dev` 块设备节点；`/dev/console` 读语义；mount syscall 与通用挂载表（S2.2）；`PT_INTERP` 动态链接（S2.5）；用户态 mkfs；proc-dev 毕业进默认档。
- 真机未验证；本片全部证据来自 QEMU。

## 六、实施与实测补记（2026-12-28，WSL2 KVM `/root/adr890-verify`，基线 `b54e7f3e`）

1. **编译与静态门禁**：`do_check` **56/56（rc=0）**。零新增 unsafe、零新增锁、零新增 syscall 号。SCC 基线两环原样（`proc_dev` 单点）；环内棘轮 `capability->storage` **保持 44**——记录编码放 `proc_dev`、`VfsError` 用文件内已导入短名（门禁按短名逐条累加，全限定 `crate::filesystem::vfs_ro::` 一行同时命中 `filesystem` 与 `vfs_ro` 两个 storage 短名计 2 站点，ADR-888 同条纪律）；`sched->capability` **233→236 登记增长**（`kind_of`/`fd_io`/grant 的结构臂，与 Aurora 臂同形，ADR-766 先例）。`tools/syzkaller/aurora_numbers.txt` 重生成（106 条）。新模块登记：`proc_dev`（service 层，出边 memory/time/diagnostics，入边 capability/sched）。
2. **QEMU 正向（KVM）**：proc-dev 档 **PASS(33)**，50.8 s，ktests **212/212**，内核 ELF sha256 `9fefdfbae1e46fee2eab8b8bf05f84198186caa40b198941d379af1e0109e990`（run 日志短哈希 `917308e2a0d5`）。`t_proc_dev_ns` 七格全真，证据行：`proc-dev-ns: ver=true up=true mem=true dirs=true dev=true ro=true seek=true total=130780 free=95712 page=4096 us=44044753 vhash=3ea8d373bbeb5394 mhash=80a76a4b08c90da5 ⇒ true`；`PDNS-CONSOLE-WITNESS` 见证行真实到达串口（证 `/dev/console` 写走串口出口）；用例栈 `used=6448/262144`。宿主 `check_proc_dev_ns` **bad=[]**：从 `kernel/src/memory/sysinfo.rs` 独立读 VERSION 重算 version 文本、从证据行计数独立重算 meminfo 文本（Python 独立实现），FNV-1a 64 与内核读回对账一致。
3. **变异证红**（均从 Windows 原始字节还原）：
   - M1 `/dev/zero` 读填 `0xAA` → `dev=false` 其余全真，`t_proc_dev_ns -> failed`，**FAIL(35)**；
   - M2 `/proc` 挂载表项 `writable:true` → 写打开不再被拒，`ro=false`，**FAIL(35)**；
   - M3 `MemUsed` 改成 `free` → `mem=false` 且宿主 mhash 不符，**FAIL(35)**。
   - 还原后复跑 **PASS(33)**，同短哈希 `917308e2a0d5`、mhash 回到 `80a76a4b08c90da5`。
4. **零回归**：默认档 **PASS(33) 118/118**；`fs-open` **PASS(33) 211/211**；`aurorafs-rw` **PASS(33) 222/222**（proc-dev 212 = fs-open 211 + 本片 1 条，数自洽）。
5. **顺带修复的既有缺陷**：ADR-886（`3b33eeb8`）拆 `exec_gate` 合臂时漏了 `AuroraDir` 臂的 cfg，纯 `fs-open` 档（无 aurorafs）编译 E0599——本片补同门控；`fs-open` 档恢复 PASS 即其证据。该缺陷在 HEAD 上已存在，非本片引入。
6. **环境注**：① `check-sbom-formats` 按工作区字节对账——从 Windows checkout tar 来的 CRLF 工作区与转换器固定 LF 输出不符（repo blob 本就是 LF、内容一致），在验证树重生成即可，无 blob 变更；② WSL 验证树须带 `.git`（`check-interface-change`/`check-doc-numbers` 依赖）；③ `tools/aurora.py` 实测已是 LF（ADR-889 记过翻转），本片补丁按现状 LF。
7. **字节对账**：11 个改动文件在 Windows 与 WSL 工作区 sha256 完全一致。
8. **明确未做 / 未验证**：完整 127 行判定链未重跑（留合并态重验）；Miri/fuzz、真实掉电、VMware 与真机未验证；`proc-dev` 未毕业进默认档；`/proc/processes`（S2.1b）、console 读语义、mount（S2.2）、动态链接（S2.5）未做。AOCI：`mm.rs` 未变动，第 10 条未触发；MCP 工具不在本会话工具表。

> AI生成
