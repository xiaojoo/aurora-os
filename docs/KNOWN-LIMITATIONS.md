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

### 1.4 TUF 链的盘上布局没为真实签名设计（**不是空间不够**）

- **缺什么**：盘上布局仍是 ADR-317 的「一层一扇区」，而一层 Lamport 签名是 **8 KiB = 16 扇区**。
  所以 `tuf-chain-gate` 档现在跑的是**结构校验**（`verify_chain`），不是真实验签。
  **扇区 72..104 放的是 `pk_anchor`（公钥摘要），不是签名本体** —— 旧注释与 ADR-317 §4 的
  字段表都写成 `signature(32)`，与代码不符，2026-12-04 一并更正。
- **为什么以前说「装不下」是误导**（2026-12-04 复算）：盘上根本**不紧张**。
  `disk_sectors = 524288`（256 MiB），`UPDATE_START_LBA = 264200`，`TUF_START_LBA = 264201`，
  六扇区格式占 `264201..264206`，**之后空余 260081 扇区 = 127 MiB**。逐方案算：

  | 方案 | 需要扇区 | 之后仍剩 | 说明 |
  |---|---|---|---|
  | A 每层 17（层头 1 + 签名 16），公钥不上盘 | 70 | 260011 | 公钥继续用 `pk_anchor` + 内核内置表 |
  | B = A + 公钥上盘（16 KiB = 32 扇区/层） | 198 | 259883 | 公钥来源独立问题 |
  | C 不动格式，只把名字改诚实 | 0 | 260081 | `tuf-chain-gate` 永远只是结构校验 |

  所以「装不下」这个说法是错的。**真正缺的是格式裁决，不是空间。**
- **为什么不补**：三个方案各有代价，且都改 ADR-317 已采纳的扇区格式：
  A 要把「一层一扇区」改成「一层 17 扇区」，`decode_layer`/`encode_layer` 与 Python 第二仪器
  全都要跟着改；C 最省事但等于承认这条链不走签名，那 TUF 的意义就只剩「版本号单调」；
  B 还要解决公钥分发（谁能保证盘上的公钥就是对的 —— 那是另一个信任根问题）。
- **什么条件下重开**：需要在 A/B/C 之间做一次明确裁决（ADR-317 的扇区格式被替换，ADR-319 §6 未决 1）。
- **另一个仍未做的**：Lamport 的一次性要求「每版本换 seed」，当前只有测试里手工按角色区分，
  没有自动化轮换（ADR-319 §6 未决 2）。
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

### 4.1 用户态写：管道就位，但没有一条判据覆盖它

- **缺什么**：ADR-336 建好了写管道（`ReadTicketKind::AuroraWrite`、`ObjRef::AuroraFile.write_slot`、
  `begin_write` 占槽、`write_chunk` 追加、`close` 提交），编译通过、`ktests 181/181` 全过。
  但**那 181 条里没有一条走 `write` 路径** —— 「用户态写 100 字节 → close → 读回」这条判据还没建。
  且 `sys_file_write`（23 号）仍只开 `fs-rw`，**`aurorafs-rw` 档下 23 号不可用**。
- **为什么不补**：要放开 23 号门控 + 建 5 条判据 + 每条配变异，是独立一片。
  混在「接线」里做，出问题时无法区分是管道错还是判据错。
- **什么条件下重开**：ADR-334 §4 的五条判据全部建立并通过。
- **必须写进用户文档的语义偏离**：提交在 `close`，不在每次 `write`。
  POSIX 保证 `write` 返回后数据已在内核里、进程崩溃不丢 —— **Aurora 若走 `close` 提交，这个保证不成立**。
- **仍未做**：`write` 判据与变异、`E_TOO_LONG`/`E_FAULT` 负样本、页缓存、并发挂载、
  多级目录创建、truncate/rename/unlink、B 树删除、真实断电注入、真机。

### 4.2 TCP 无拥塞控制与 SACK（**前置条件未做，不是"忘了接线"**）

- **缺什么**：内核 TCP 仍是**单段重传 + 固定 200 ms RTO**；
  `crates/host-tcp` 里的 `cc.rs`(NewReno) / `sack.rs` / `cookie.rs` / `rto.rs` / `reasm.rs`
  是**纯函数、已测（132 个宿主测试）、未接线**（`lib.rs` 自己标着）。
  只有 `isn` 接了（`kernel/src/network/isn_source.rs`）。
- **为什么"只接 `cc.rs`"没有意义**（2026-12-04 复算，不是推断）：
  拥塞控制的作用是**限制在途字节数**（`cwnd` vs `flight = snd_nxt - snd_una`）。
  而本仓库的 TCP 是**「发一段等一段」**：
  1. `tcp_send_payload` 每次只 `arm_retx` 一段，`RetxState` 只记一条（ADR-203 §60-67）；
  2. 重传载荷用**全局一份 1460 字节缓冲**（`RETX_BUF`），`socket.rs:1079-1080` 那句注释
     自己写着"它能工作的前提是本仓库的 TCP 是发一段等一段的语义"；
  3. 于是 `flight` 最多等于一个 MSS，而 `cwnd` 初值是 `IW_SEGMENTS = 10` 段 ——
     **`flight < cwnd` 恒成立**，`NewReno::on_ack` 的慢启动/拥塞避免/快速重传三个分支
     **一个都不会被触发**。接上去只是每来一个 ACK 调一次纯函数，行为与今天逐字节相同。
  所以真正缺的是**三个前置件**，它们不是拥塞控制的一部分：
  ① **每连接重传队列**（今天全局一份，ADR-205 未决 1）；
  ② **发送窗口/在途字节记账**（今天没有 `snd_wnd`，也没有 `snd_una` 的跟踪）；
  ③ **多段连续发送**（今天一次一段、等 ACK 再发下一段）。
- **为什么不补**：这三件合起来是"重写 TCP 发送侧"，属于独立切片；
  而且没有 packetdrill 级别的测试床，改了也验不出来（QEMU 里两边都是自家栈，
  丢包与乱序只能靠注入，无法证明真实网络行为）。
- **什么条件下重开**：①每连接重传队列落地（ADR-205 未决 1 关闭）；
  ②有 packetdrill 或等价的**外部**测试床。两者缺一，接了也只是自证。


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
## 6. 维护约定

- 本文件**不**列外部条件阻塞项（那些在 `docs/release/RELEASE-CHECKLIST.md` 的 `blocked-external`）。
- 本文件**不**列未验证项（那些在 `bringup.md` 与发布清单）。
- 新增条目必须写「缺什么 / 为什么不补 / 什么条件下重开」三段，缺一段就不算记录。
