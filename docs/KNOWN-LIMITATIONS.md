# KNOWN LIMITATIONS

状态：**持续维护**。本文件记录**已知的、被接受的**能力缺口 —— 不是待办清单（那是 `BACKLOG.md`），
也不是未验证项（那是 `docs/hardware/bringup.md` 与发布清单的 `blocked-external`）。

**纪律**：每一条都要写清「缺什么」「为什么不补」「什么条件下重开」。
写「暂不支持」而不写原因的条目，等同于没有记录。

## 1. 安全加固

### 1.1 无 KASLR（内核地址空间布局随机化）

- **缺什么**：内核镜像固定链接在 `0xffffffff80000000`（`kernel/linker.ld`），
  `-C relocation-model=static`（`.cargo/config.toml`），启动期不做基址随机化。
- **为什么不补**：KASLR 的前置是**内核可重定位**。Linux 的做法是 `CONFIG_RELOCATABLE=y`（**默认开**），
  代价是镜像大约大 10%、重定位表运行时丢弃。Aurora 走的是 Limine 加载**不可重定位**内核这条路，
  改它要动镜像布局、Limine 协议假设，以及所有依赖固定 VA 的代码（页表、符号化回溯、crash 记录）。
  见 `docs/adr/ADR-313-REQ203可行性与边界.md` §2.3。
- **什么条件下重开**：出现独立 ADR 决定「内核改为可重定位」，且该 ADR 覆盖上面三处影响面。
- **裁定（2026-12-02）**：使用者已裁定**暂不实施**（ADR-315 §5）。「决定不做」与「做到了」是两件不同的事，`REQ-203` 因此仍未勾选。
- **验收口径**：原指标「熵 ≥ 20 bit」**已被修订**为「≥ 9 bit 或明确不做」——
  因为 Linux x86_64 自己的 KASLR 虚拟地址随机化只有 **9 bit**（物理地址另算），
  Kconfig 原文：「only 10 bits of entropy are theoretically possible」。20 bit 从来不是主流能做到的数。

### 1.2 无栈保护（stack canary / `-fstack-protector`）

- **缺什么**：内核函数没有 canary 插桩，栈溢出不会在函数返回时被检测。
- **为什么不补**：栈保护是**编译器特性**，不是内核自己写的。Linux 的
  `arch/x86/include/asm/stackprotector.h` 只负责「canary 从哪来、什么时候换」，
  真正的插桩由 GCC/Clang 的 `-fstack-protector-strong` 完成。
  Rust 侧实测（2026-12-02，本机 1.99.1 稳定版）：
  - `-C stack-protector=strong` → `error: unknown codegen option`
  - `-Z stack-protector=strong` → `error: the option Z is only accepted on the nightly compiler`
  手写 canary 需要逐函数插桩，Rust 侧做不到，主流也没有人这么走。
- **什么条件下重开**：Rust 把 `-C stack-protector` 稳定化；或使用者裁决「内核改 nightly 构建」
  （代价：破坏「同工具链可复现」，`docs/BASELINE.md` 的 `toolchain` 字段与 CI 都要改）。
- **裁定（2026-12-02）**：使用者已裁定**暂不实施**（ADR-314 §7）。C/C++ 路径也实测过（ADR-314 §8）：clang 能生成 canary，但覆盖不到内核里 99% 的 Rust 代码。
- **补偿措施**：内核栈已有 guard page（`stage_cpu_protections()` 的 #DF 栈换页），
  它检测的是**越界写**，不是**返回地址被改写**——两者不是一回事，不能互相冒充。

### 1.3 已达成、不算缺口（列在这里是为了避免被当成缺口）

W^X（`linker.ld` 的 PHDRS 三段权限分离）、SMEP/SMAP（`stage_cpu_protections()` 开完读回 CR4 复核，
`fault-no-smap` 负样本让「没开成不启动」变红）—— 这两项**有证据**，列在这里是为了避免被误当成缺口。

### 1.4 TUF 链盘上布局（**已达成，不算缺口**）

- **曾经的缺口**：ADR-317 的「一层一扇区」装不下 Lamport 的 8 KiB 签名；`tuf-chain-gate`
  当时只做结构校验（`verify_chain`）。扇区 72..104 是 `pk_anchor`，旧注释误写成 `signature(32)`。
- **已交付（2026-12-04 → 12-05）**：
  - ADR-340 方案 A：一层 49 扇区（层头 1 + 签名 16 + 公钥 32），四层链 + 授权 + 吊销 = 198 扇区；
  - ADR-342：真实验签（`verify_chain_full`）、按角色授权、授权表记公钥摘要、签名方工具 `tools/tuf_sign.py`；
  - ADR-343 决策 1+2：两把内置 root 锚点 + 49 扇区「旧 root 签新 root」过渡层，TUF 区扩到 **247 扇区**；
  - 门禁 `check-tuf-layout` / `check-rotation-isolation` / `check-tuf-seed-tool`，
    QEMU `tuf-gate` 实测 `签名=真 锚点=2 区=247扇区 ⇒ true`。
- **为什么不补**：不再是缺口。保留本节是为了记录它曾经错在哪里（「装不下」是误导，
  真正缺的是格式裁决）以及交付路径（ADR-340/342/343）。
- **什么条件下重开**：若换掉 Lamport（ADR-341 复核结论是保留）、或要把多签阈值/跨多代
  免重编换根做进来（ADR-343 未决），那时重新裁决盘上格式。
- **仍未做的真缺口（不是本节的主题）**：生产 root 钥匙保管（两个锚点仍是 `[1;32]` / `[9;32]`
  测试种子），这属 ADR-033「没做到的」第 2 条与发布清单 REQ-301。

## 2. 启动与更新

### 2.1 验签只检测不拒启

- **缺什么**：`stage_signature_check()` 真调、结果真打，但生产档不因验签失败拒启。
- **为什么不补**：拒启需要 W5 身份/槽位 + ADR-011 正式方案 + W12 生产钥匙，三者都未到位。
  开发档的拒启实验只证明机制，不证明生产安全启动。
- **什么条件下重开**：生产钥匙与 ADR-011 正式方案落地。

## 3. 硬件与平台

### 3.1 真机零条已测

- **缺什么**：`docs/hardware/bringup.md` 的 51 条（H-01…H-51）**全部**是「待测 / 未验证」，
  目标机型表仍是「待填」。所有结论都来自 QEMU（q35 / ich9-ahci / OVMF，TCG）。
- **为什么不补**：没有目标机型就没有 M7 的通过。这不是代码能解决的。
- **什么条件下重开**：使用者提供机型表，逐条填真机读数。
- **门禁**：`check-hardware-bringup`（ADR-312）会拦住任何「待测被写成已测」的改动。

### 3.2 多段 MCFG 只解析第一条（**不是**"拒绝"）

- **缺什么**：只认**第一条** MCFG 记录。`parse_mcfg`（`bus/acpi.rs:1309`）把整表读进栈上 **128 字节**，
  `decode_mcfg`（`:1235`）再按 `(len - 44) % 16 == 0` 校验记录条数是否整齐。
- **实际行为（2026-12-04 按代码复算，不是印象）**：

  | 段数 | 表长 | `parse_mcfg` | 结果 |
  |---|---|---|---|
  | 1 | 60 | 通过 | 正常 |
  | **2 ~ 5** | 76 ~ 124 | 通过 | **接受，但只映射第一条记录的 ECAM 窗口** |
  | 6+ | 140+ | `Truncated` | 拒启（超 128 字节栈缓冲） |

  **上一版这段写错了**：它说多主桥机器"会被**拒绝**而不是静默只用第一段 —— 拒绝比猜好"。
  那句话是错的。2~5 段的机器**不会拒启**，会带着只覆盖第一条记录的 `ECAM` 窗口正常启动 ——
  正是 ADR-310 自己批评的那个"静默错误"形状。6 段以上确实拒启，但原因是 `Truncated`
  （超固定缓冲），**不是**旧文写的 `BadMcfgLength`；后者只在 `rest % 16 != 0` 时触发，
  而任何合规表都满足它 ⇒ 这条闸对真表从不生效。
- **为什么不补**（也就是为什么这样选）：多段要改 `parse_mcfg` 的固定 128 字节缓冲与返回值形状
  （`(base, start, end)` 单条 → 多条），并让 `pci::init` 按 segment 选择窗口。那是 M5 的 PCI 枚举扩展，
  不是补一个常量能装下的。**在补上之前，这类机器是"能启动但只看得见第一个 host bridge"**，
  而不是"起不来"——这个差别决定运维该不该布这类机器。
- **什么条件下重开**：M5 的 PCI 枚举扩展到多段。重开时必须同时改这张表与 ADR-310 §6。

## 4. 文件系统与网络

### 4.1 AuroraFS 可写：未 `fsync` 数据不抗掉电、无后台 writeback，及若干后端边界（ADR-885 更新）

- **缺什么**：ADR-885 落地后写模型改为「共享写缓存 + 显式 `fsync`（98）COW 提交」——`write` 写共享写缓存，不 close 不 fsync 跨句柄立即可读；`close` 只释放句柄、不丢未落盘缓存也不触发落盘；`open(OPEN_WRITE)` 新路径不写 1 字节占位。
  因此 **POSIX 式「write 返回即持久」仍不成立**：未 fsync 的脏页只驻内存写缓存，掉电/断电后丢失（回退到上一次成功 fsync / COW 发布代）；同时没有后台 writeback 线程，长期不 fsync 的文件不会自动落盘。
  2026-12-28 注：旧版此节写的「close 仍提交并释放」「open 写 1 字节占位」在 ADR-885 下已过期，不再成立；旧版「内核缺 mkdir/rename/truncate 号」也已补上（104–109 号，见下「仍未做」的适用范围限制）。
- **为什么不补**：每次 write 同步落盘在当前 COW 模型下等价「每次 write 一个完整事务」，代价与写放大高；使用者已在 ADR-885 决策门明确裁决采用「共享写缓存 + fsync」。后台 writeback 线程则需额外审计 `RANK_FS_TXN` 与块驱动锁/中断窗口的嵌套。
- **什么条件下重开**：一份新 ADR 明确「每次 write 同步提交」或「后台周期 writeback」的时延、崩溃恢复判据，并配真实掉电验证方案。
- **仍未做（适用范围与后端边界，不与上面混账）**：
  · `*at`（104–109 号：`openat`/`mkdirat`/`renameat`/`unlinkat`/`truncate`/`ftruncate`）只在 `aurorafs-rw` 档接 AuroraFS 后端，其它档回 `E_NOSYS`；FAT32 卷不接这组新号。`rename` 目标已存在返回 `E_EXISTS`（不支持原子替换覆盖）；`truncate`/`ftruncate` 只支持缩小或不变（不支持扩展到更大长度）。
  · `rootfstype=aurorafs` 的 GPT 分区 AuroraFS 根**已支持**（ADR-895 S3.1，2026-12-29）：`root=PARTUUID` 定位分区（FAT 探测不中时按 AuroraFS 再探），根后端经 `PartitionView` 在分区内 LBA 读写/seek/exec/fsync，整盘根路径不变；`root=` 只负责定位分区、后端由 `rootfstype=` 决定（与 Linux 同语义）——只给 `root=PARTUUID=<AuroraFS 分区>` 不给 `rootfstype=aurorafs` 时 FAT 根挂载**可见地**失败，不静默回退。宿主安装器与冷启动判据见 `tools/aurora_install_esp.py`（P1/N1/N2）。另注：`w=`（可写卷目标）仍是整盘/独立 FAT 卷语义，`w_port()` 与修复前的 `port()` 同型「0 当未设置哨兵」——`w=` 若指到 AHCI 口 0 会静默回默认口 4，本条随 S3.1 记入 BACKLOG 待另片修复。
  · **S3.2 首片已落地但安装器仍不是可引导安装介质**（ADR-896，2026-12-29）：`crates/aurorafs-mkfs` 共享纯库＋Ring3 `mkfs.aurora`/`parttool`/`aurora-install`＋块设备 syscall 122–125＋稀疏双文件 LBA 备份已通过 QEMU `blockdev` 档与宿主 Python 第二仪器；但仅实现 `--erase` 清空语义（无保留分区分支），未做 rootfs 骨架拷贝、临时挂载、引导文件组装（ESP 只写 1024B 探针负载）与系统内重启提示/触发；备份仅 GPT 头尾＋根/ESP/MKFS 前 12 扇区且无自动恢复工具；未验证真实掉电/更新中断/真机。S3.3 首片（ADR-897）已落地 `.aurpkg` v1 解析/验签＋AuroraFS 批量 COW 安装/失败回滚 ktest 与宿主第二仪器；但 Ring3 `aurora-store` 与 `aui-store` 对接、安装后立即执行新 CLI、inode mode 落盘、生产 TUF 信任锚/轮换与真实掉电注入仍未做。
  · 从 AuroraFS 执行 ELF 现支持静态 `ET_EXEC`（ADR-886，经 ring3 装载模型与签名覆盖闸），不支持 `PT_INTERP` 动态链接/`ET_DYN` PIE，也尚未在 boot 产品启动链默认从 `/sbin/init` 自启 PID1（当前自启 PID1 仍用内嵌夹具）；不支持写时映射 mmap 文件页；写缓存单文件上限 64 KiB、总缓存项 16（用户态经缓存写入的路径仍受此 64 KiB 约束）。分配器位图与 `mkfs` 容量已由 ADR-887 扩展：`AURORAAL` v2 为 32×u64 位图（2048 块），内核 `ALLOC_BLOCKS=2048`、`mkfs` 镜像 2048 扇区（1 MiB），旧 v1 记录显式拒绝；309 KiB 级 BusyBox 可经 `write_file` 同步事务直写落盘（不受 64 KiB 缓存上限约束，单文件仍受 `MAX_OBJECT_BYTES` 1 MiB 与卷 LBA 0..2047 容量限制）并逐字节读回。另注：此前 ADR-887 记录的两项既有问题（`write::execute` 不继承旧 `manifest.entry_count` 导致 `Namespace::scan` 误报、`fs-open,aurorafs-ro` 组合 cfg 门控缺失编译不过）均已在 ADR-888 修复并实测通过（`fs-open,aurorafs-ro` 行恢复 PASS(33)，215/215，只读产品 11 项全过）。`mkdir` 对墓碑路径同名新建时 `entry_count + 1` 的边角情形仍按 `lookup` 语义处理（见 ADR-888 §4.4）。
  · 并发多挂载者、真实断电/掉电注入、真机磁盘写入均未验证。

### 4.2 TCP：多段在途的拥塞控制联动（重传队列已按 ADR-753 落地，见 §5.4）

**2026-12-14 按代码复核**：上一版（2026-12-12）写「缺的是每连接重传队列」——**那句话过期了**。
ADR-753（2026-12-13 采纳并实施）把 `ConnState.retx` 换成 `RetxQueue<12>`、全局 `RETX_BUF`
换成 192 槽共享载荷池，`t_tcp_retx_queue` 承重判据（两段同时在途 / 只重传最老 / 部分 ACK 裁剪）
已在判定表内。产品路径点位（`grep -rn host_tcp::`，不含 `ktests/`，2026-12-12 数）：

| 模块 | 产品路径点位 | 在哪 |
|---|---|---|
| `cc::NewReno` | **13** | `tcp_conn.rs` 的 `pub cc`、`socket.rs` 的 `usable_to_send`/`cc_snd_una` |
| `sack::` | **22** | `tcp.rs` 的选项序列化与 `SackRx` |
| `cookie::` | 7 | `tcp_conn.rs` 的 `cookie_prf` |
| `rto::Rto` | 4 | `tcp_conn.rs`（`Rto::adr203()`） |
| `reasm::Reasm<8>` | 5 | `tcp_conn.rs` |
| `window::SendWindow` | 3 | `tcp_conn.rs` |
| `isn::` | 5 | `network/isn_source.rs` |
| `retx::RetxQueue<12>` | 经 `RetxQ` 别名 | `tcp_conn.rs:85/137`（ADR-753，2026-12-13 起） |

- **缺什么**：**多段在途下 cc 分支行为的承重判据**。ADR-753 §5 把「window/cwnd 的多段连续发送
  联动」列为下一步：队列现在允许两段同时在途，但慢启动/拥塞避免/快速重传三个分支在真实丢包
  形状下是否被触发、读数是什么，还没有判据看着。旧版「每连接只记一段 ⇒ `flight <= MSS` ⇒
  `flight < cwnd` 恒成立」的推理**前提已随队列落地失效**，分支行为必须重新实测，不得照抄旧结论。
- **为什么不补**：改 cc 行为要有 packetdrill 或等价**外部**测试床才能证明真实网络行为
  （QEMU 里两端都是自家栈，丢包与乱序只能靠注入，无法自证）。没有测试床，改了也只是自证。
  外部测试床本身是 REQ-501（blocked-external，在发布清单记账）；这里记的是**代码侧判据缺口**。
- **什么条件下重开**：①packetdrill 或等价外部测试床到位；②一份 ADR 裁决 cc 分支的判据形态
  （哪些丢包形状、哪些读数算触发、负样本怎么证红）。


### 4.3 /proc 与 /dev 合成命名空间：S2.1 边界（ADR-890/891，2026-12-28）

- **缺什么**：S2.1 范围（ADR-890/891，机制见各 ADR 补记）：`/proc/{version,uptime,meminfo,processes}` 与
  `/dev/{null,zero,console}`（`proc-dev` 特性档，默认关；processes 经 ADR-891
  Once provider 注入，boot 期安装、读无锁）。**没有** per-pid 目录（`/proc/<pid>/…`）、
  `/dev` 块设备节点（mount syscall 与动态挂载表见 ADR-892，§4.4）；
  `/dev/console` 读回 EOF（不偷 21 号的控制台输入）；合成句柄 dup 是值拷贝（独立游标，
  不共享偏移）；stat size 恒 0（Linux procfs/devfs 约定）。`/proc/processes` 是 Aurora 自有观测文件
  （表头 + 每活进程一行整数观测），不承诺 Linux 兼容。
- **为什么不补**：per-pid 目录需动态目录枚举与更多命名裁决。console 读语义
  涉及会话输入仲裁。`proc-dev` 毕业进默认档须重跑完整判定链（本片只单跑零回归）。
  （processes 曾经的环约束——`proc_dev -> sched` 会成 `sched -> capability -> proc_dev -> sched`
  新 SCC——已由 ADR-891 的 Once 注入解开：编译期边降为 `proc_dev -> once` 环外叶。）
- **什么条件下重开**：per-pid 目录 ADR；完整判定链重验后裁决 proc-dev 默认开。
- **证据**：`t_proc_dev_ns` 八格判据（processes 与 ktest 直扫 `proc_info` 逐字节对账，
  两条独立路径互为第二仪器）+ 宿主 `check_proc_dev_ns` 独立重算 version/meminfo 文本 FNV 对账；
  proc-dev 档 PASS(33) 212/212、ADR-890 M1–M3 与 ADR-891 M1–M2 变异证红复绿、
  默认/fs-open/aurorafs-rw 零回归（ADR-890/891 补记）。


### 4.4 mount/umount2/switch_root：S2.2 边界（ADR-892，2026-12-28）

- **缺什么**：110/111/112 三号与 16 槽动态挂载表见 ADR-892（`mount` 特性档，默认关；
  挂载能力句柄 boot 授 init，普通进程拒 -4；busy 拒卸 -16；switch_root 根重绑 +
  put_old 旧根安置，不自动 exec）。**没有**：挂载委托与路径白名单收窄（S2.2b）、
  MNT_FORCE 强卸、fstab 式持久化（用户态 init 职责）、113–119 预留号未实现（回 NOSYS）、
  NOEXEC/NOSUID 等 flags（仅 RDONLY）。满表（-6）负样本未被 ktest 覆盖——测试拓扑只有
  一块可挂卷，同卷双挂被正确拒 -21，凑不满 16 槽；AuroraFS 动态挂载臂需
  `mount,aurorafs-rw` 档编译验证（见 ADR-892 补记）。
- **为什么不补**：委托收窄涉及句柄转移时的权限交集与白名单继承，须单独裁决；
  MNT_FORCE 要处理强卸后既有句柄的 IO 语义（Linux 亦谨慎）；fstab 是用户态策略。
- **什么条件下重开**：S2.2b 委托 ADR；强卸语义 ADR；完整判定链重验后裁决 mount 默认开。
- **已知既有欠账（本片发现，未顺手改）**：`fs-rw + aurorafs-rw` 特性组合会同时激活
  两个 `MOUNTS` cfg 变体（编译 E0428）——HEAD 上已存在，既有判定档从未用该组合；
  本片测试档用 `mount,fs-rw` 与 `mount,aurorafs-rw` 分开避开。


### 4.5 动态链接：S2.5 边界（ADR-893/894，2026-12-29）

- **缺什么**：S2.5a/b 装载链机制见 ADR-893（`dynlink` 特性档，默认关）：内核解析 PT_INTERP/ET_DYN、
  rt 装载主+解释器＋段 va 页圆整、Linux 初始栈/auxv 最小集、AT_RANDOM（SI 页 512）、120 号 arch_prctl＋每任务 FS、
  签名档动态对象 fail-closed；tools/s5 动态管线构建 shared libc.so/ld-musl。
  **没有**：真实 musl 动态链接端到端（S2.5c：内核 mmap 三缺口已按 ADR-894 补齐——121 号
  SYS_MMAP_FILE 提供文件背/PROT_EXEC/固定 VA，`mmap-file` 档默认关；余 port 动态
  mmap/mprotect 接线与端到端，ADR-894 片 b）；
  PIE 主程序（裸 ET_DYN 仍拒）；多对象签名清单（D5-B TODO）；dlopen；AT_HWCAP/vDSO。
- **为什么不补**：页圆整＋TLS＋musl 动态管线是 S2.5b 的独立裁决面（120 号已裁决，实施待做）；
  多对象签名是格式级变更（ADR-886 单载荷余量 96B）。
- **什么条件下重开**：S2.5b/c 按 ADR-893 分片推进；完整判定链重验后裁决 dynlink 默认开。
- **证据**：t_dynlink_elf 十格＋verify_dynlink 端到端（DYNLINK-E2E-OK）＋M1–M3 变异＋五档零回归
  （ADR-893 补记）。


## 5. 已交付但曾被记为缺口的（防止重复记账）

### 5.1 virtio-blk 多扇区长请求 —— **已交付**

- `ASYNC_MAX_SECTORS = 8`（`kernel/src/driver/virtio.rs:425`），租约携带 sectors，
  读完成长度 `sectors*512+1`、写 1，`sectors_done = sectors`。
- `AsyncBlock::max_transfer_sectors`：AHCI 128、virtio-blk 8、NVMe 1，`read_at_async` 按能力分段。
- probe 复位污染已由 `rebind_for_test`（`virtio.rs:523`）修复 —— §590 查明的根因是
  `t_virtio_probe` 复位设备后 `bind_all` 因 `DEV_COUNT > 0` 幂等返回、不重建队列，
  **不是槽重叠、跨页或描述符数量**。
- 用例 `t_virtio_async_long`（`ktests/driver/virtio.rs:557`）；提交 `fffa4d0`。
- 2026-12-02 复跑：`--features virtio-blk,fs-rw` PASS(33)、`t_virtio_async_long -> ok`、
  `ktests: total=195 passed=195 failed=0`。

**为什么单列一节**：BACKLOG §589 写「未交付」、§591 写「交付」但结尾写「未提交 Git」，
两条记录**都过期了**（后来提交了）。只读 BACKLOG 的某一段会把已交付的东西记成缺口，
进而重复投入。**查缺口必须以 `git log -S` 与实跑为准。**

### 5.2 TUF 链的签名 —— **已换成真实密码学**

- ADR-316 的 `placeholder_sign()`（crc32c 混合，不是签名）已**删除**。
- 换成 `crates/host-aurorafs/src/{sha256,lamport}.rs`（ADR-319）：SHA-256 + Lamport 一次性签名。
- SHA-256 对三条 FIPS 180-4 官方向量（`abc`、空串、448 位）；Lamport 有 8192 次逐字节翻转的量具自证。
- `cargo test -p host-aurorafs` **125 passed**。
- **仍未做**：盘上布局装不下 8 KiB 签名（见 §1.4）、seed 轮换未自动化。
### 5.3 AuroraFS 的另外三项偏离（**已解，曾被 §4.1 记成缺口**）

2026-12-11 按代码逐条复核；三项都在 ADR-386/388/403/430 里解掉了，§4.1 因此只剩"提交点在 close"一条：

| 项 | 结论 | 证据 |
|---|---|---|
| 单次写上限 4096 | **已解：64 KiB 上限 + 稀疏页缓存** | ADR-885 后 `MAX_CACHED_FILE_BYTES=65536`、`BUF_BYTES=4096`；超限显式拒绝并保留已有缓存内容（ktest `aurorafs-userwrite` ③） |
| "先探测再提交"不原子 / open 写占位 | **已解（ADR-885 修订 A3）** | `filesystem/fs_open.rs` 精确匹配 `NotFound` 才进待创建/缓存视图、`Err(error)` 透传不吞 Io 错，写 open 不调用 `write_file` 落盘占位；`check-fs-open-atomic` 机器对账 |
| B 树没有 `remove` | **已解** | `crates/host-aurorafs/src/btree.rs` 的 `delete`/`delete_at`/`delete_leaf`/`delete_internal` + 5 条删除用例（ADR-430） |

**为什么单列一节**：这三项原先在 §4.1 的"仍未做"里躺着，读的人会去重做已经做完的东西。
这正是 AGENTS.md 那条「判断 X 没实现之前先搜三个地方」的反例现场。

### 5.4 TCP 每连接重传队列 —— **已交付**（ADR-753，2026-12-13）

- `tcp_conn.rs:84-85`：`RETX_QUEUE_DEPTH = 12`、`pub type RetxQ = host_tcp::retx::RetxQueue<12>`；
  `:137` `pub retx: RetxQ`（替换单段 `RetxState`）。
- `socket.rs:1228-1232`：`RETX_POOL_SLOTS = 16 × 12 = 192` 槽共享静态载荷池（替换全局一份 `RETX_BUF`），
  每连接按 slot id 有界取池，满则停发不覆盖。
- 承重判据 `t_tcp_retx_queue`：两段同时在途 / 只重传最老段 / 部分 ACK 裁剪；host-tcp 宿主 133/133。
- **仍未做**：多段在途下 cc 分支行为的承重判据（见 §4.2）；packetdrill 外部测试床（REQ-501，发布清单）。
- 旧缺口出处：ADR-203 决策4/未决1、ADR-205 未决1-2、ADR-379 §6 未决3 —— 均已被 ADR-753 supersede。

### 5.5 AuroraFS 页缓存接线 —— **已交付**（ADR-433；ADR-757 补盘身份）

- `filesystem/aurorafs.rs:145/149`：非直读路径走 `vfs_ro::cached_read`，卷键为
  `aurora_cache_vol(disk)`（域常量 ^ disk_tag，ADR-757，2026-12-13）——不再是格式常量 `slot_a`。
- 接线证据：run-24693 `aurorafs-pagecache hits=0->1 ⇒ true`；ADR-757 片 `fs-open,aurorafs-ro` 档
  product 十格全真、盘隔离格 true（run-25845），整链 `/aurora` 只读产品闭环行转符合（matrix-757）。
- 旧缺口出处：BACKLOG §671 与 33106/33177（WP-5 ⑦"只交判据没交接线"）——**该表述过期**，
  2026-12-12 差距报告已核实接线完成，本条自 §4.1 移出。

## 6. 维护约定

- 本文件**不**列外部条件阻塞项（那些在 `docs/release/RELEASE-CHECKLIST.md` 的 `blocked-external`）。
- 本文件**不**列未验证项（那些在 `bringup.md` 与发布清单）。
- 新增条目必须写「缺什么 / 为什么不补 / 什么条件下重开」三段，缺一段就不算记录。

> AI生成
