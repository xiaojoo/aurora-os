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

### 4.1 AuroraFS 可写：只剩"提交点在 `close`"这一条真语义缺口

**2026-12-11 按代码复核**：上一版（2026-12-04）把四项偏离并列记成缺口，其中三项后来已被
ADR-386/388/403/430 解掉 —— 那三项**移到 §5.3**，本节只保留仍然成立的那一条。

- **缺什么**：**提交点在 `close`，不在每次 `write`**。
  `capability/handle.rs` 的 `close` 里才调 `commit_write_buffer(wslot)`；
  `write` 返回时数据只在写缓冲里。**POSIX 的"write 返回即持久"在 Aurora 上不成立**
  —— 进程在 write 之后、close 之前崩溃，这段数据丢。这是 ADR-334 §2 记过、
  ADR-338 钉成判据（③④两格断言"失败后盘上停在上一次成功提交的内容"）、**至今没有消除**的偏离。
  **必须写进用户文档**（这是产品语义，不是实现细节）。
  2026-12-13 补注：显式 `fsync`（syscall **98**，ADR-752）已接——write 后可主动提交且不释放写槽，
  close 仍提交并释放；但"write 返回即持久"的默认语义仍未成立，本条缺口原样保留。
- **为什么不补**：改提交点要动 `begin_write`/`write_chunk`/`close` 三处与票的生命周期；
  而 POSIX 那条保证在当前 COW + 事务模型下等于**每次 write 一个事务**（WAL 式的代价）。
  属独立切片，需要一份会改用户可见保证的 ADR。
- **什么条件下重开**：一份新 ADR 明确"每次 write 提交"的代价与判据改法。
- **仍未做（与上面那条是两批，别混账）**：
  · **内核入口缺三个**：`user.rs` 里 fs 号有 10/22/23/24/25/26/70/71/80/98（98=fsync，ADR-752），
    **没有 rename / truncate / mkdir**。`host-aurorafs` 的 `execute_rename` /
    `execute_truncate` / `execute_unlink` 完整事务已在 host 层落地（ADR-387/389/402），
    **内核没接**——这是"内核分派层缺号"，不是"host 层没做"。
  · 并发挂载、多级目录创建（`execute` 里 `EntryKind::File` 写死，放开即可）；
  · `fs_open` 的占位写会覆盖旧内容（open 即写 1 字节占位；正解是 open 不写盘、首写建条目）；
  · 真实断电注入、真机。
  （页缓存接线一项已于 ADR-433 落地、ADR-757 补盘身份，移到 §5.5，不再列在这里。）
- **口径提醒**：上一版把"待做"与"已经解掉的"混在一节里，读者会把**做完的**当成**还要做的**。
  **清单过期比没有清单更坏**——这一节就是活例子：它落后了 6 个 ADR。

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
| 单次写上限 4096 | **已解：槽链 64 KiB** | `filesystem/aurorafs_writebuf.rs`：`BUF_BYTES=4096` × `MAX_CHAIN_SLOTS=16`（ADR-403）；ktest 用 **65537** 打超限，close 后读回上一次提交内容 |
| "先探测再提交"不原子 | **已解** | `filesystem/fs_open.rs` 明写「ADR-388：一次调用，不探测」，走 `write_file` 的 `expect_inode` 语义 |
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
