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

### 1.4 TUF 链的盘上布局装不下真实签名

- **缺什么**：盘上布局仍是 ADR-317 的「一层一扇区」，而一层 Lamport 签名是 **8 KiB = 16 扇区**。
  所以 `tuf-chain-gate` 档现在跑的是**结构校验**（`verify_chain`），不是真实验签。
- **为什么不补**：签名 8 KiB、公钥 16 KiB，四层链就是 32 KiB 签名 + 64 KiB 公钥。
  盘上格式怎么排（一层 16 扇区？签名与层头分开？公钥改用 Merkle 树压到 32 字节？）
  是个需要单独裁决的设计问题，不是「多读几个扇区」能了结的。
- **什么条件下重开**：ADR-317 的扇区格式被替换（ADR-319 §6 未决 1）。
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

### 3.2 多段 MCFG 不解析

- **缺什么**：只认第一条 MCFG 记录；`len` 不是 `44+16k` 的表直接 `BadMcfgLength`。
- **为什么不补**（也就是为什么这样选）：真机若有多个 PCI host bridge（每段一条记录），会被**拒绝**而不是静默只用第一段 ——
  拒绝比猜好。但那意味着这类机器起不来。见 ADR-310 §6。
- **什么条件下重开**：M5 的 PCI 枚举扩展到多段。

## 4. 文件系统与网络

### 4.1 AuroraFS 写入：宿主全过，QEMU 差世代推进

- **缺什么**：ADR-327 把 `WRITE_STEPS` 从 9 步扩到 11 步（加 `AllocManifest`/`WriteManifest`），
  superblock 改为指向新 manifest，用 `publish_data_object_transaction` 保证同代。
  **宿主测试 143 条全过**，含「重启后经 `Namespace::mount` 查回」那条。
  但 **QEMU 里仍失败**：`发布失败 ... rec.gen=8 alloc.gen=8` ——
  `transaction_target` 要求 `record.generation > current.allocator.generation`，两者都是 8，**世代没前进**。
- **为什么不补**：`CowAllocator::record()` 返回 `state(self.active)`，而 `allocate` 写 `state(target)` 后切 `active`。
  世代字段是否在 `allocate` 里前进、以及 `CowNodeAllocator::allocate(1)` 是否真的成功，**都未验证**。
  这需要再加一层日志逐次打 `allocate` 前后 `active`/`generation`，不是读代码能定的。
- **什么条件下重开**：查清世代为什么停在 8，并让 QEMU 里 `可读=true`。
- **本片已修的**：manifest 与 superblock 同代发布的**结构**（步骤表、COW 写新块、指向新 manifest）；
  宿主侧的端到端判据改走**真实重启路径**（`Namespace::mount`）而不是直连树根 ——
  第一版直连树根绕过了 manifest，测不出它有没有发布。
- **仍未做**：`/aurora` 仍 `writable: false`、页缓存、并发挂载、多级目录创建、truncate/rename/unlink、B 树删除。

### 4.2 TCP 无拥塞控制与 SACK（纯函数层未接线）

- **缺什么**：内核 TCP 仍是**单段重传 + 固定 200 ms RTO**；
  `crates/host-tcp` 里的 `cc.rs`(NewReno) / `sack.rs` / `cookie.rs` / `rto.rs` / `reasm.rs`
  是**纯函数、已测（132 个宿主测试）、未接线**（`lib.rs` 自己标着）。
  只有 `isn` 接了（`kernel/src/network/isn_source.rs`）。
- **为什么不补**：接线要改 `socket.rs` 的重传状态机与发送窗口，属于 ADR-266 之后的独立切片。
- **什么条件下重开**：packetdrill 测试床可用（否则接线了也没法验）。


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
