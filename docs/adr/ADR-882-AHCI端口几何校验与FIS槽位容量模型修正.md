# ADR-882：AHCI 端口几何校验与接收 FIS 槽位容量模型修正

状态：已采纳（2026-12-28，使用者批准「按主流做法、不使用最省事方式」并授权起草后直接编码；实测验收读数见文末「实测验收结果」）
关联：AHCI 1.3.1 规范 §3.1（HBA 内存寄存器 `CAP`/`PI`/`VS`）与 §10.2（端口寄存器 `PxFIS`/`PxCLB`）、Linux 主线 `drivers/ata/ahci.h`（`AHCI_MAX_PORTS`）与 `drivers/ata/libahci.c`、ADR-029（驱动三处不一致以谁为准）、ADR-109/111（`fs_open` 口 5 根卷与 `fs_rw` 口 4 可写卷）、ADR-247（kdump 独立捕获内核共享 AHCI DMA 布局）、AGENTS 硬约束 1/3/4/5/6、BACKLOG 长期架构演进 P0.1

> 写作纪律：已采纳 ADR 与有测试证据的事实优先于本文的目标设计；每条结论标「实测」「代码核对」或「设计目标」。

## 背景

### 1. 触发事实（2026-12-28 实测）

- 在 VMware Workstation Pro 26 上给 Aurora 挂 SATA 虚拟硬盘（AHCI 控制器 `sata0`）后，内核不挂载真实磁盘，根文件系统回退到内存内嵌只读演示卷（`live-root.fat`，17,408 字节）。
- 实机串口日志（VMware UEFI，真 VMware 实跑）明确记录：
  `[warn] boot: 存储没认领上 TooManyPorts(30)，状态区读不到 ⇒ 按最坏情况处理`。
- 同一次启动的 PCI 枚举日志记录到 VMware SATA 控制器 `0000:11.0 vend=0x15ad dev=0x07e0 cfg08=0x01060100`（class `0x01`、subclass `0x06`，AHCI 接口寄存器 MMIO BAR 位于 `0xe0000000` ECAM 窗口内）。
- 对照 QEMU q35（ICH9 AHCI，6 个端口，`PI` 位图 `0x3F`）下既有 AHCI 路径全部正常。也就是说：**不是 `.vmdk` 没格式化，也不是 VM 没有加控制器，而是内核 AHCI 驱动在端口几何认领阶段拒绝了控制器**。

### 2. 代码核对（修改前 `eb2bd7b2` 逐行读代码所得）

1. **FIS 区实际有 16 KiB（64 槽），判据却拿一页 4 KiB（16 槽）去卡**
   - `kernel/src/driver/ahci.rs` 一次分配 `RING_PAGES = 64` 页（256 KiB）共享 DMA 环：`OFF_CLIST=0x0000`（命令表头）、`OFF_CTBL=0x1000`（命令表）、`OFF_RXFIS=0x02000`（接收 FIS 区起点）、`OFF_DATA=0x06000`（数据缓冲起点）。
   - 接收 FIS 区字节跨度为 `OFF_DATA - OFF_RXFIS = 0x4000`（16,384 字节 = 16 KiB），每端口槽宽 `RX_BYTES = 0x100`（256 字节），**可容纳 `64` 个槽位**。
   - 而 `init()` 第 1386 行写死判据为 `pi_ones > (mm::PAGE as u32 / RX_BYTES as u32)`，即 `pi_ones > 16`——**用了单个页大小 `mm::PAGE` 而非 FIS 区真实跨度 `OFF_DATA - OFF_RXFIS`**。这是一个跨布局常量引错导致的陈旧容量阈值。
   - 槽位函数 `rx_off(num) = OFF_RXFIS + RX_BYTES * num` 按**端口号 `num`**（而非紧凑序号）索引。

2. **MMIO 端口块边界检查用「置位个数 `pi_ones`」而不是「位图跨度 `port_span`」**
   - `need = PORTS_BASE + PORT_STRIDE * pi_ones`（`0x100 + 0x80 * pi_ones`）。
   - AHCI 端口寄存器块的地址由**端口号**决定：`port_off(num, reg) = PORTS_BASE + PORT_STRIDE * num + reg`。若 `PI` 位图稀疏（例如 `pi = (1<<0) | (1<<29)`，置位个数 `pi_ones = 2`，最高端口号 `29`），现有 `need` 只算到 `0x200`（仅够前两个端口块），而端口 29 的寄存器块末端在 `0x100 + 0x80*30 = 0x1000`。
   - 稀疏位图下会**低估 BAR MMIO 访问边界**；虽然后续单次读写仍受 `DriverCtx` 窗口边界拦截不越界解引用，但几何自检本身失真，`t_ahci_claim` 的 `space_ok` 同样用了 `i.ports`（`popcount(PI)`）也存在同一低估口径。

3. **`enumerate()` / `start_port()` 端口遍历本身正确，不需要重写**
   - `enumerate()` 循环 `num in 0..32u8` 并检查 `i.pi & (1u32 << num) != 0` 跳过未实现位，`ports` 数组固定 32 格，`start_port(num)` 按真实 `num` 写 `PxFB = ring_pa + rx_off(num)`。
   - kdump 捕获内核通过 `capture/src/lib.rs` 硬编码共享同一组偏移常量：`CAPTURE_AHCI_CLIST_OFFSET=0x0000`、`CTBL=0x1000`、`RXFIS=0x2000`、`DATA=0x6000`，并且同样按 `CAPTURE_AHCI_RXFIS_OFFSET + port * 0x100` 取槽位（`capture/src/ahci.rs:128`）。**这组偏移是主内核与捕获内核之间的二进制布局契约，本 ADR 不动它们**。

### 3. 为什么现在必须按「模型对齐」修，而不是改一个数字了事

如果把第 1386 行简单改成 `> 32` 就提交：
- 没有修掉 `pi_ones` 计算 MMIO `need` 的稀疏位图低估问题；
- 没有把「架构端口上限（32）」与「当前 DMA 布局的 FIS 槽位数（64）」两个概念分开，未来一旦有人缩 `OFF_DATA` 或改 FIS 区大小，又会悄悄产生「判据以为能装、槽位按端口号索引却越界写进数据区」的漏洞——FIS 区后面紧挨着 `OFF_DATA` 数据缓冲，FIS 槽位重叠/越界会直接污染磁盘数据 DMA 缓冲；
- 没有可宿主直测、可变异证红的纯函数载体，只靠真机碰巧撞出 30 口才红，判据本身得不到机械自证。

因此采用 Linux `libahci` 的主流建模方式：**以硬件规范定义架构端口数上限（`PI` 为 32 位寄存器，上限 32），遍历与校验以位图跨度与显式布局容量为准，纯几何计算与 MMIO/DMA 访问解耦成可独立测试的纯函数模块**。

## 决策

### 1. 保持共享 DMA 环布局与 kdump 二进制契约不变

- 保留单次 `ctx.alloc_dma(RING_PAGES * mm::PAGE)`（64 页 = 256 KiB）分配方式与全部既有偏移常量（`OFF_CLIST`、`OFF_CTBL`、`OFF_RXFIS=0x2000`、`OFF_DATA=0x6000`）不变。
- `kdump` 的 `capture/src/lib.rs` 常量、`preflight_capture`/`prepare_capture` 与捕获内核读取路径一个字节不改。既有页框账测试（`t_ahci_claim` 对 `MOD_AHCI` 存活帧数与 `free_frames` 的核对）保持原语义通过。
- 不新增 `DriverCtx` 的 `alloc_dma`/`free_dma` 多分配点，不引入新锁、不新增 `unsafe`（驱动树 `#![forbid(unsafe_code)]` 保持覆盖整个新模块）。

### 2. 双容量概念分离：`MAX_AHCI_PORTS`（架构上限）与 `rx_slots`（布局槽容量）

- 新增常量 `MAX_AHCI_PORTS: usize = 32`，定义为 AHCI `PI` 寄存器的架构位宽上限（`PI` 是 32 位寄存器，置位数 `pi_ones ∈ 0..=32`），对齐 Linux 主线 `drivers/ata/ahci.h` 的 `AHCI_MAX_PORTS`（32）。
  - 按门禁规则登记进 `docs/architecture/capacity-baseline.toml`：`value = 32`，`linux_source` 写明 AHCI `PI` 32 位寄存器与 Linux `AHCI_MAX_PORTS` 出处，`is_tradeoff = false`（这是硬件接口位宽规定的值，不是按开发机拍的取舍）。
- `rx_slots` 由现有布局常量推导：`(OFF_DATA - OFF_RXFIS) / RX_BYTES`（本布局 = 64）。在 `ahci.rs` 用编译期断言 `const _: () = assert!(...)` 锁死纯模块规范常量与 `ahci.rs` 的 `PORTS_BASE`/`PORT_STRIDE`/`RX_BYTES` 一致，以及 `rx_slots >= MAX_AHCI_PORTS` 对当前布局成立。

### 3. 纯几何校验函数与位图跨度语义

新增纯模块 `kernel/src/driver/ahci_geom.rs`：
- 零 `unsafe`、零 `crate::` 外部依赖（只用核心类型/算术），可被内核直接编译，也可由宿主 crate 通过 `#[path]` 原样引入测试（与 `host-percpu` 同一机制，**内核与宿主共享同一份源码，无第二份实现**）。
- 提供 `pub fn validate(pi: u32, cap_ports: u32, vs: u32, abar_size: u64, rx_base_off: u64, rx_slots: u32, max_ports: u32) -> Result<PortGeometry, PortGeomError>`，校验顺序与映射结果严格保持既有对外行为兼容：

| 顺序 | 判据（纯函数内） | 返回纯错误 | `ahci::init` 映射的既有 `AhciError` |
|---|---|---|---|
| 1 | `pi.count_ones() != cap_ports` 或 `pi.count_ones() == 0`（含 `pi == 0`） | `PortsDisagree` | `PortsDisagree { pi, cap_ports }`（与旧代码完全一致） |
| 2 | `(vs >> 16) < 1` | `VersionTooOld(vs)` | `VersionTooOld(vs)`（与旧代码完全一致） |
| 3 | `pi_ones > max_ports`（产品传 `MAX_AHCI_PORTS = 32`） | `TooManyPorts { count, limit }` | `TooManyPorts(count)` |
| 4 | 位图跨度 `port_span = 32 - pi.leading_zeros()`；`port_span > rx_slots` | `FisSlotsExceeded { span, slots }` | 新增 `AhciError::FisSlotsExceeded { span: u8, slots: u8 }`（与「端口数超架构上限」区分原因；宿主测试断言其被触发，非空转分支） |
| 5 | `abar_need = PORTS_BASE + PORT_STRIDE * port_span`；`abar_need > abar_size` | `BarTooSmall { need, have }` | `RegionTooSmall { need, have }`（变体名与旧代码完全一致，仅 `need` 改用正确跨度计算） |

- 成功后返回 `PortGeometry { pi_ones, port_span, abar_need, rx_end_off }`（`rx_end_off = rx_base_off + RX_BYTES * port_span`，保证末个使用槽的末字节严格不超过 FIS 区末界）。
- 槽偏移统一出口：`pub fn slot_rel_offset(slot: u32, slot_bytes: u64) -> Option<u64>`（用 `checked_mul` 防乘法溢出），`ahci::rx_off(num)` 改为 `OFF_RXFIS + ahci_geom::slot_rel_offset(u32::from(num), RX_BYTES)`（以 `checked_add` 兜底，越界不返回静默回绕值）。所有槽区间满足：在 `[OFF_RXFIS, OFF_DATA)` 内、两两不重叠、256 字节对齐。
- 为什么 `port_span` 而不是 `pi_ones` 决定 FIS 末界：因为 `rx_off(num)` 按**端口号 `num`** 索引，若 `PI` 只有第 29 位为 1，则 `port_span = 30`，必须使用槽号 `29`（偏移 `OFF_RXFIS + 29*0x100`），不能用紧凑序号 0 去覆盖别人槽位。校验 `port_span <= rx_slots` 正好保证最后一个置位端口号对应的槽位落在 FIS 区内。
- `MAX_AHCI_PORTS` 在 32 位 `PI` 实机硬件上第 3 格（`pi_ones > 32`）数学上恒不触发——**为避免「恒真/恒假空转门禁」**，纯函数显式保留 `max_ports` 入参：产品入口传常量 `MAX_AHCI_PORTS`，宿主测试与内核 ktest 显式传更小的合成 `max_ports`（如 16）验证第 3 格确实能返回 `TooManyPorts` 并指名 `count/limit`，从而证明这条判据本身有牙（与 ADR-350/375「改值看门禁红不红」同一纪律）。

### 4. `ahci.rs` 接线与 `t_ahci_claim` 口径修正

- `ahci.rs` 顶部 `pub(crate) use` 或不导出额外符号：`driver/mod.rs` 声明 `pub(crate) mod ahci_geom;`，仅 `ahci.rs` 与 `ktests` 内部使用；`module-interfaces.toml` 的 `modules.driver.source_modules` 增加 `"driver/ahci_geom"`，`test_targets` 增加新用例名。因为 `ahci_geom` 与 `ahci` 同属逻辑模块 `driver`，模块间 `dependencies` / `allowed_callers` 不变，`module-dependencies.md` 不需修改。
- `init()` 删除第 1382–1388 行手写 `need`/`pi_ones` 块，改为调用 `ahci_geom::validate(pi, cap_ports, vs, size, OFF_RXFIS, FIS_SLOTS, MAX_AHCI_PORTS as u32)`，把 `FIS_SLOTS` 定义为 `(OFF_DATA - OFF_RXFIS) / RX_BYTES` 的常量表达式；保留 `pi_ones` 仅用于 `Info.ports`（语义注释明确写 `popcount(PI)`，现有日志与 `t_ahci_claim` 比较 `e.n == i.ports` 不变）。
- 修正 `t_ahci_claim` 的 `space_ok`：由 `PORTS_BASE + PORT_STRIDE * i.ports <= i.size` 改为按 `i.pi` 经同一纯函数（或 `32 - i.pi.leading_zeros()` 口径封装）计算出的 `port_span` 检查 `PORTS_BASE + PORT_STRIDE * port_span <= i.size`——与生产 `init` 同一公式，避免测试与产品各写一套 `space_ok`。

### 5. 宿主影子测试 crate `host-ahci`

按仓库既有 `host-percpu`/`host-once` 影子 crate 惯例新建 `crates/host-ahci`：
- `src/lib.rs` 用 `#[path = "../../../kernel/src/driver/ahci_geom.rs"] pub mod ahci_geom;` 直接引内核纯模块原文，不复制粘贴实现；`#![cfg_attr(not(test), no_std)]` 保持与同类影子 crate 一致。
- 零外部依赖（仅标准库测试断言），`crates/host-ahci/tests/geometry.rs` 写独立集成测试，另配模块内单元测试覆盖边界算术。
- 按仓库接线纪律同步：根 `Cargo.toml` workspace `members`、`docs/architecture/crates.toml`（`crate.host-ahci`）、`tools/gen_baseline_snapshot.py` 的 `PACKAGES`（注意保持该文件既有 CRLF 行尾）、`.github/workflows/s1.yml` 的宿主测试与 Miri 两行、SBOM 三格式（`sbom.json` 由 `aurora.sbom_current()` 生成并转 spdx/cdx，全部保持 LF）与基线快照/文档包数。
- 本 slice **不修改任何 syscall 号、不改中断/TLB/任务回收、不改 `mm`/`sched`/`trap`、不新增锁**。

### 上下文、资源所有权、错误分类与阻塞性（模板要求）

- 运行上下文：纯几何函数 `ahci_geom::*` 不读硬件寄存器、不碰内存映射、不分配，**可在任何上下文调用**（BOOT/KERNEL/IRQ_OFF/ISR_TOP 均可，零阻塞）。
- `ahci::init` 仍在原启动/查询上下文调用 `DriverCtx`（原有 `alloc_dma`/`map_mmio` 上下文约束不变，不在 ISR 中分配）。
- 资源所有权：`RING` DMA 句柄所有权与 `DriverCtx` 句柄表一致，无新增资源种类；`PortGeometry` 为 `Copy` 纯值对象。
- 错误分类：`PortsDisagree`/`VersionTooOld`/`RegionTooSmall`/`TooManyPorts`/`FisSlotsExceeded` 属 **B 资源/设备能力不满足契约**，返回 `Result` 由调用方升级（启动路径现有策略为拒绝认领并走既有安全回退，不 panic、不静默改映射）。

## 备选方案（认真比较过，说明为什么不选）

1. **方案 A（省事捷径）：只把第 1386 行的 `mm::PAGE` 改成 `4 * mm::PAGE` 或把阈值 16 改成 32/64**
   - 不选：虽能侥幸过 VMware 30 口，但留下两处真实几何错误（`need` 用 `pi_ones` 低估稀疏位图 MMIO 边界；FIS 槽数与 `OFF_DATA` 布局常量脱钩，未来缩 FIS 区无自检）。违反「不要使用最省事的方式」与用户「走主流」的要求。
2. **方案 B：推翻共享 256 KiB 环，改成 Linux `libahci` 那样每端口独立 `alloc_dma`（per-port DMA handle）**
   - 认真评估后**本阶段不采用**，原因是仓库特定硬约束而非偷懒：现有 kdump 捕获内核（ADR-247，`capture/src/lib.rs`）硬编码共享同一连续 DMA 物理布局（`RXFIS` 在 `+0x2000`、`DATA` 在 `+0x6000`），捕获内核与主内核靠这块共享物理区对接。若每端口独立分配，必须同时重写 `prepare_capture`/`kdump` 传递契约与页框账判据，改动面从「几何判据修正」膨胀成「kdump 捕获 ABI 重构」，风险与收益不匹配。
   - 同时本布局 FIS 区已有 16 KiB（64 槽），远超 AHCI 32 位 `PI` 上限的 32 个端口——**当前瓶颈不是 FIS 物理内存不够，而是判据把 16 KiB 误当 4 KiB**。采用「保持共享环 + 精确几何模型」是以最小资源代价消除根因的正确主流方案，而不是最省事方案。
3. **方案 C：给 VMware 厂商 ID `0x15ad` 开特判分支（遇到 VMware 就跳过端口数检查）**
   - 不选：特判厂商既掩盖了代码里 `mm::PAGE` 引错的通用 bug，又破坏「判据对任何硬件一致」的原则（AGENTS 硬约束 7 精神）。修正后的几何校验对 QEMU、VMware、真机一视同仁。
4. **方案 D：把 `rx_slots` 直接放大或重排 FIS 区到 `PxFB` 按紧凑序号分配**
   - 不选：把槽索引从「端口号」改成「紧凑序号」虽然也能装下稀疏位图，但会改变 `rx_off` 既有寻址语义并迫使 `read_port`、`preflight_capture`、kdump 三处同步改写索引映射，扩大改动面且没有任何收益（现有 64 槽本就装得下 32 个架构端口）。

## 影响

**正面影响**
- 修掉三个真实的几何模型缺陷：① FIS 容量误判（拿一页比 16 KiB 区）；② 稀疏 `PI` 位图 MMIO 边界用 `popcount` 低估；③ 槽索引与槽界校验不一致的隐患（槽界与端口号索引对齐校验）。
- VMware AHCI（30 端口位图）在驱动认领阶段不再被误拒，后续配合端口口号选盘/挂载配置（S0.2/S0.3 后续片）可识别 SATA 硬盘。
- 纯函数与宿主共享源码使端口几何错误可以在宿主毫秒级、Miri 下零成本测试，不依赖 QEMU 启动才能发现。

**代价与负面影响（如实写）**
- 新增一个 workspace 成员 `host-ahci`，宿主测试包数从 35 变为 36，SBOM 包成员数 +1，CI 测试/Miri 命令行各多一个 `-p host-ahci`，基线 `host_tests` 总数随新增用例增加。
- `AhciError` 新增一个变体 `FisSlotsExceeded`：对外 Debug 字符串出现新标签（只在极端布局异常时触发；内核内不是 `#[repr(C)]` 跨二进制 ABI 类型）。`init` 若遇到 `FisSlotsExceeded` 比旧版错误消息更精确，不会把 FIS 槽区装不下误报成 BAR 太小。
- `t_ahci_claim` 的 `space_ok` 公式修正后，在稀疏位图合成场景会更严格；真实 QEMU（连续 `0x3F` 位图）下新旧公式数值完全相同，不影响现有 QEMU 用例通过。
- 本次**只修控制器认领几何**，不会自动改变桌面文件管理器的根选择策略（根卷 `fs_open::PORT=5` / `/w` `fs_rw::PORT=4` 的卷挂载在 S0.2/S0.3 片处理；若 VMware SATA 盘正好挂在 AHCI 口 5 且为 FAT32 整盘格式，根挂载将可直读真实盘；在口 0 时仍走默认口策略——这一点在测试结论里如实写清，不夸大成「任何口自动认」）。

## 验收与负样本

> 以下判据均已实测跑过，实测数字、ELF/ISO 指纹与原始证据日志位置见文末「实测验收结果」段。

- **宿主测试（`cargo test -p host-ahci`）**：计划不少于 14 条，覆盖：
  - QEMU ICH9 连续 6 口（`pi=0x3F`，`cap_ports=6`，`abar_size` 真实尺寸）；
  - VMware 30 口（`pi=(1<<30)-1`，`cap_ports=30`），`max_ports=32` 下接受、`port_span=30`；
  - 32 口满配（`pi=u32::MAX`，`cap_ports=32`）且 `port_span=32`、`rx_end_off` 不超过 `OFF_DATA`；
  - 稀疏位图 `pi=(1<<0)|(1<<29)`：`pi_ones=2` 但 `port_span=30`，验证 `abar_need = 0x100 + 0x80*30`（旧公式得 `0x200` 的错误值必须在测试中作为反例对照断言不等）；
  - 最高位单口 `pi=1<<31`：`port_span=32`，`rx_off(31)` 末字节 `<= OFF_DATA`；
  - 各失败分支独立红：空 `PI`、`pi` 与 `cap_ports` 不一致、`vs` 主版本号 0、`pi_ones` 超传入 `max_ports`（例如 `max_ports=16, pi_ones=30` 证 `TooManyPorts` 非空转）、`port_span > rx_slots`（合成小 `rx_slots`）证 `FisSlotsExceeded`、`abar_size = abar_need - 1` 证 `BarTooSmall` 而 `abar_size = abar_need` 通过；
  - `slot_rel_offset` 乘法溢出返回 `None`。
- **内核 ktest**：新增 `t_ahci_port_geometry`（`ktest!(KT_AHCI_GEOM, t_ahci_port_geometry);`）
  - ① 在 QEMU 内直接调用纯函数复核上述关键合成矩阵（走内核里同一份代码）；
  - ② 若 `ahci::init()` 已成功认领真实控制器（`ahci::info()` 为 `Some`），读回 `i.pi`/`i.cap_ports`/`i.vs`/`i.size` 用纯函数重算并断言与 `Info.ports` 一致，且遍历 `i.pi` 全部置位端口号计算 `rx_off(num)` 槽区间，两两不重叠且全部落在 `[OFF_RXFIS, OFF_DATA)` 内、256 字节对齐；若 `info()` 为 `None` 则只跑合成矩阵（用例自足，不假设前序用例已认领硬件）。
  - ③ 日志打印一行 `ahci-geom: pi=0x… span=… pi_ones=… slots=… … ⇒ true` 锚点。
- **变异证红（每条先备份 sha256，变异跑后逐字节还原并核对 sha256）**：
  - M1（宿主）：把 `port_span` 计算改回用 `pi_ones`（复现旧口径）→ 稀疏位图与最高位单口测试精确红；
  - M2（宿主）：把槽界判据 `port_span > rx_slots` 临时改为 `pi_ones > rx_slots` → 合成 `port_span` 大但 `pi_ones` 小 或槽位边界用例精确红；
  - M3（宿主）：把 `abar_need` 中 `PORT_STRIDE` 用错或 `>` 改成 `>=` → 恰等边界测试精确红；
  - M4（门禁）：把 `MAX_AHCI_PORTS` 源码值改 31 而基线表不改 → `check-capacity-baseline` 精确红并指名 `MAX_AHCI_PORTS`（证明双向门禁咬住新常量）；还原后复绿；
  - M5（门禁）：新增 `host-ahci` 故意漏登记 `PACKAGES` → `check-baseline-packages` 精确红（验证新 crate 没被统计漏）。若接线流程已一次配齐，则在临时隔离目录验证该变异，不留脏工作区。
- **QEMU 回归与门禁**：
  - WSL2 独立干净构建树跑默认 `do_build([])` + `do_check`（56 道门禁，含 `check-driver-ctx`、`check-unsafe`、`check-module-interfaces`、`check-interface-change`、`check-capacity-baseline`、`check-baseline-packages`、`check-crates`、`check-sbom`、`check-sbom-formats`、`check-doc-numbers`、`check-assembly-fresh`）。
  - QEMU KVM 下跑 AHCI/storage 相关 ktest 与默认 ktests（核对 `t_ahci_claim`、`t_ahci_disk`、`t_ahci_recovery`、`t_ahci_async` 等既有用例不退化，新 `t_ahci_port_geometry` 通过）。
- **真 VMware Workstation Pro 26 第二台仪器验证（本机 `vmrun`）**：
  - 用本 ADR 代码构建的 `desktop-ui,ps2-kbd` 内核打包 ISO，在 VM 的 `sata0:5` 挂仓库 `make_fat32_deep.py` 配方转出的 FAT32 `.vmdk`、`sata0:4` 挂 `make_fat32_rw.py` 配方转出的可写 FAT32 `.vmdk`（均为整盘 superfloppy FAT32，LBA 0 即 BPB）。
  - 判据 ①（AHCI 认领成功）：串口**不再出现** `TooManyPorts(30)`，打印 AHCI 认领/起口成功日志（`ahci:` 口 4/口 5 起口与盘识别行）；
  - 判据 ②（根卷真挂载）：串口「文件系统回填 FAT32 根卷 总容量」不再是 `17408B`（预期为 `fat32-deep.img` 的真实容量 `34336768B`），文件管理器根卷目录项数不再是演示卷的 5 项；
  - 判据 ③（可写 `/w` 卷）：串口出现 `desktop-ui: 文件管理器已接入 /w 可写卷 文件=3项 可写=true`；
  - 判据 ④：全程 `panic=0`、`#DF=0`、零异常退出。若根/卷因内核其它层（如端口固定 5 的局限）未达预期，如实记录读数，不把部分通过写成全部通过。
  - 同时记录宿主机侧 `.vmdk` 文件或第二解析器核对 FAT 卷容量来路。

## 迁移与回滚

- **迁移**：纯增量接线。`ahci.rs` 的 `init` 内部校验换成纯函数调用；`rx_off` 公式不变（只改用纯函数计算槽偏移再断言不溢出）；对外 `Info` 字段、`AhciError` 既有变体及含义、MMIO/DMA 布局常量全部保持兼容。kdump 无需迁移。
- **回滚条件与方式**：若 QEMU AHCI 存储测试或真机出现比基线多的失败，直接回退单个提交（`ahci.rs` 恢复内联校验、`driver/mod.rs` 去模块声明、`ktests` 去新用例、移除 `host-ahci` workspace/CI/SBOM/基线接线）。回滚后行为回到 `eb2bd7b2`（QEMU 正常、VMware AHCI 仍 `TooManyPorts(30)`），无持久数据格式或盘上布局变更，**没有不可回滚项**。

## 未决

1. **桌面根卷 `/` 与可写卷 `/w` 的端口号硬编码（`fs_open::PORT=5`、`fs_rw::PORT=4`）**：本 ADR 只让 AHCI 驱动认领 VMware 30 端口控制器并正确校验端口几何；当 SATA 硬盘挂在 VMware 其它 SATA 口号（如 `sata0:0` 即 AHCI 口 0）时，桌面不会自动把口 0 选为 `/` 或 `/w`。由长期演进 P0.2（块设备注册表 `dev_id`）与 P0.3（`PartitionDisk` 与 `root=UUID/PARTUUID` 按卷标识选根）关闭，需另立 ADR。
2. **稀疏位图下非 0 起始引导口与状态区盘选择**：`boot_port()` 已经按 LBA 1 `EFI PART` 在枚举出的真实盘列表里动态找引导盘（不是写死 0），但 `fs_open::PORT` 固定 5 与 `boot_port` 的动态端口在 VMware 稀疏槽位下的对应关系需在 P0.2/P0.3 一并整理。
3. **DMA 物理地址 <4 GiB 硬限制（`PhysAbove4G`）**：本 ADR 不改 32 位 `PxCLB`/`PxFB` 低 32 位写法；在内存大于 4 GiB 的真机上若 `phys_alloc` 给出 4 GiB 以上物理页，现有 `PhysAbove4G` 拒绝逻辑保留（后续按 AHCI 1.3 `PxCLBU`/`PxFBU` 高 32 位支持做独立 ADR，不混进本 slice）。

## 实测验收结果（2026-12-28 回填）

全部代码与测试在独立干净 worktree（`H:/aurora-os-ahci`，分支 `feat/ahci-port-geometry`，基于 `eb2bd7b2`）编写，验证在 WSL2 隔离目录 `/root/ahci-test` 由 `git -c core.autocrlf=false -c core.eol=lf archive` 导出的纯 LF 基线树 + 本 ADR 改动副本上执行；真 VMware 验证在本机 VMware Workstation Pro 26 上以 `vmrun` 实际开机。

### 1. 宿主纯函数测试与变异证红（实测）

- `cargo test --offline -p host-ahci`：**13 passed / 0 failed**（`crates/host-ahci/tests/geometry.rs` 13 条集成用例）。
- 5 组变异全部精确变红、还原原字节（核对 sha256 一致）后复绿：
  - M1（`port_span` 改回 `pi_ones`）：宿主测试 `rc=101` 红，命中 `sparse_bitmap_span_differs_from_popcount_for_mmio_need`；
  - M2（槽界判据 `port_span > rx_slots` 改 `pi_ones > rx_slots`）：`rc=101` 红，命中 `fis_slot_span_limit_rejects_high_port_index_even_when_popcount_fits_slots`；
  - M3（BAR 边界 `>` 改 `>=`）：`rc=101` 红，命中 `bar_size_exact_boundary_is_inclusive_pass_and_minus_one_fails`；
  - M4（源码 `MAX_AHCI_PORTS` 改 31 不改基线）：`check_capacity_baseline()` 返回 `MAX_AHCI_PORTS 值不符: 基线=32 源码=31（kernel/src/driver/ahci_geom.rs）`；
  - M5（临时从 `PACKAGES` 去掉 `"host-ahci"`）：`check_baseline_packages()` 返回 `host-ahci（能跑宿主测试）不在 PACKAGES 里 —— 它的测试不会进基线`。
- 门禁先咬后收紧的真实过程（如实记录）：首轮 `do_check` **55 ok / 1 fail**，唯一红 `check-module-interfaces` 给出三类精确提示：① `driver->memory` 环内边因移除 `mm::PAGE` 引用站点数由 40 降到 39（要求棘轮收紧）；②～③ 7 个被 `ahci.rs` 跨文件引用的 `ahci_geom` 公有符号漏登 `public_api`（`MAX_AHCI_PORTS`/`PortGeomError`/`SPEC_PORTS_BASE`/`SPEC_PORT_STRIDE`/`SPEC_RX_BYTES`/`slot_rel_offset`/`validate`）。按门禁要求把棘轮收紧到 39 并补齐 7 项 `public_api` 登记后，`do_check` 复跑 **56 ok / 0 fail、rc=0**。

### 2. 官方 56 道门禁与基线（实测）

- 宿主基线：`PACKAGES` 由 36 增至 **37** 包（原 `BASELINE.md` 散文写「当前 35 个包」与既有 36 包已漂移 1，本次一并按机器值修正为「当前 37 个包」）；`host_tests` 基线标记由 **1741** 变为 **1754**（其中 `host-ahci` 13 条）。`gen_baseline_snapshot.py --write` 与 `--check` → `baseline ok: tests=1754 fuzz=6 checks=56`。
- `gen_adr_index.py` 重生成：`INDEX.md` 由 848 份变为 **849 份**（新增 ADR-882，编号不冲突）。
- SBOM：`workspace_packages` 由 54 变为 **55**（packages 条目 102→103），`sbom.json`/`sbom.spdx.json`/`sbom.cdx.json` 三格式由 `sbom_current()` + `sbom_convert.py` 生成（纯 LF），`check-sbom` 与 `check-sbom-formats` 在 56 道内实测绿。
- `aurora.do_build([])` + `aurora.do_check(elf)`：**56/56 全部 [ok]，退出码 0**（含 `check-driver-ctx`、`check-unsafe`、`check-module-interfaces`、`check-interface-change`、`check-capacity-baseline`、`check-baseline-packages`、`check-assembly-fresh`、`check-nofloat` 等）。`Cargo.lock` 仅新增 `host-ahci` 一条 4 行 package 记录，无外部依赖变化。

### 3. QEMU KVM ktests 回归（实测，跑前确认 WSL 内无其他 qemu/cargo 进程）

| 档位 | 内核 ELF 指纹 | 判定与退出码 | 用例统计 | 新用例行 |
|---|---|---|---|---|
| 默认档 `do_run([], 150, accel="kvm")` | 26,228,048 B，sha256 `ad637c58504e3fc2c7f479a1d8bddf2f5b2b843153e7e5e54b1b39abfd8b6d63` | **PASS**，QEMU rc=33，用时 25.7s | `ktests: total=116 passed=116 failed=0` | `t_ahci_port_geometry -> ok`（`stack used=1224/262144`） |
| `ahci-scratch` 档 `do_run(["ahci-scratch"], 150, accel="kvm")` | 26,398,296 B，sha256 `53516d02a11a2f11eecb5633e2208e8b2ab5916b8f681ce693963efe452315d7` | **PASS**，QEMU rc=33，用时 30.8s | `ktests: total=125 passed=125 failed=0` | `t_ahci_port_geometry -> ok`（`stack used=1224/262144`） |

- 两档中 `t_ahci_claim`/`t_ahci_disk`/`t_ahci_high_lba`/`t_ahci_write`/`t_ahci_flush`/`t_ahci_recovery`/`t_ahci_async` 等全部既有 AHCI 用例均保持通过；两档 `fail`/`[fatal]`/`panic` 命中均为 0 行。
- 两档串口锚点行一致：`ahci-geom: slots=64 pi_ones=30(span30)/span32 hw_checked=1 slots_seen=6 ok=true`（`hw_checked=1` 证明真实硬件路径确实跑了 `ahci::init` 与槽区间核对，`slots_seen=6` 对应 QEMU `PI=0x3F` 的 6 个真实槽位）。
- kdump 捕获共享布局未动（`OFF_RXFIS`/`OFF_DATA` 原值），相关 kdump 路径未触发既有语义变化。

### 4. 真 VMware Workstation Pro 26 第二台仪器验证（实测）

- 镜像：用本 ADR 代码构建 `desktop-ui,ps2-kbd`（桌面内核 ELF **56,230,168 B**，sha256 `95e135af778b67687b01768bc22041cc3e9fd53fcc59322eccd0265d6225cf4a`），`xorriso` 打双引导 ISO（**60,196,864 B**，sha256 `925a060cc284411a5df921429e72c9649e95e5dcad117844feba370dde7495bf`）。
- 虚拟盘：用仓库配方现算（隔离目录，不触碰运行中/既有测试盘）并 `qemu-img convert` 成单文件稀疏 VMDK：根 FAT32 深目录卷（`make_fat32_deep.py`，原卷 34,336,768 B）挂 `sata0:5`（AHCI 口 5）；可写 FAT32 卷（`make_fat32_rw.py`，原卷 1,082,368 B）挂 `sata0:4`（AHCI 口 4）。VM 为 UEFI、1024 MiB 内存、2 vCPU。
- 改前基线（同一台 VMware 机实测）：`存储没认领上 TooManyPorts(30)` → 根 `总容量=17408B 文件=5 目录=1`，无 `/w` 行。
- 改后实测串口原文（串口总长 72,607 B）：
  - `boot: 存储已认领 abar=0xff828000 端口=30`
  - `ahci: 起口0` … `ahci: 起口29` 30 个端口引擎全部拉起；
  - `desktop-ui: 文件系统回填 FAT32 根卷 总容量=34336768B 已用=332B 文件=18 目录=14 只读=true`
  - `desktop-ui: 文件管理器已接入内核 FAT32 根卷 根目录=3项 文档目录=0项 只读=true`
  - `desktop-ui: 文件管理器已接入 /w 可写卷 文件=3项 可写=true`
  - `desktop-ui: ready` 正常到达；统计：`TooManyPorts=0`、`panic=0`、`#DF=0`、`[fatal]=0`。
- 验证后用 `vmrun stop hard` 正常关机，交付目录（gitignored）保留 `.iso`、`.vmx` 与两块 `.vmdk`，可直接在 VMware Workstation Pro 双击 `.vmx` 打开查看 FAT32 目录与 `/w` 可写卷。
- **边界与未验证项（如实写）**：
  1. 这两块测试盘是整盘 superfloppy FAT32 卷、没有 M6 启动状态区记录，内核 `boot_guard` 按既有规则判 `模式=Safe`（`读到的连续失败=3 阈值=3 读不到=true`）——这是既有启动循环保护对无状态区磁盘的既定行为，非本次改动引入。
  2. 已验证 VMware 实机 AHCI 认领、端口启动、根只读挂载与 `/w` 可写卷挂载；**未在 VMware GUI 内自动化点击写文件并断电重启核 `.vmdk` 落盘持久**（内核 AHCI 写盘路径已由 QEMU `t_ahci_write`/`t_ahci_flush` 等用例覆盖；用户打开交付 VM 后可在文件管理器 `/w` 卷直接手工验证写持久）。
  3. 根卷 `fs_open::PORT=5` 与 `/w` `fs_rw::PORT=4` 端口号硬编码仍在（按设计留给 P0.2/P0.3 块设备注册表与按卷 UUID 选根 ADR）；BIOS 模式下 `bootstrap_va_res` OOM 仍未解，VMware 需 UEFI。
  4. 未重跑完整 `aurora.py test` 130 行判定矩阵、Miri 与 600 秒 fuzz、物理真机 M7。（附注：此前在旧提交 `1974b11f` 上跑的后台完整矩阵于 00:56 左右进程外部中断，停在 50 个 run 日志、`matrix_test.exit` 未生成，不构成完整矩阵结论。）
  5. AOCI：本会话 AOCI MCP 工具未挂载，索引未更新（本次未改 `kernel/src/memory/mm.rs`，改动集中在 `driver/`、ktests、host 影子测试与架构/基线文档）。
