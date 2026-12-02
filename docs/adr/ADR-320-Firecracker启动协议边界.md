# ADR-320：Firecracker 启动协议的可行性边界（不实现，只界定）

状态：**提议（2026-12-02）**，待使用者裁决。关联：ADR-278 §2（S7 出口）、ADR-313；BACKLOG §616。

> 本 ADR **不实现** Firecracker 启动。它核实三件事：Firecracker 到底怎么启动 guest、
> QEMU `microvm` 能不能当验证台、Aurora 现在离它有多远。**它不替使用者选。**

## 1. 已核实的事实（含两次自我更正）

### 1.1 Firecracker 用 `vmlinux` + `boot_args`

`docs/getting-started.md` 原文：

```
KERNEL="./$(ls vmlinux* | tail -1)"
KERNEL_BOOT_ARGS="console=ttyS0 reboot=k panic=1"
"kernel_image_path": "${KERNEL}", "boot_args": "${KERNEL_BOOT_ARGS}"
```

内核镜像是 **`vmlinux`（ELF）**，没有 bootloader，`boot_args` 是命令行字符串。

### 1.2 更正一：ACPI 缺失**不**阻断启动（读码实测）

本 ADR 初稿写「`acpi::init` 拿不到 RSDP 会 `log_fatal!`，那是硬阻断」——**这句是错的**：

1. `log_fatal!` 展开是 `serial::line("fatal", …)`，**只打日志，不停止**（`diag/serial.rs:587`）。
2. `acpi::init` 失败后 `stage_acpi_and_pci()` **继续**：`pci::init` 收到 `mcfg_base = None` 会退回 CAM。
3. 真正的硬依赖是 **MADT**，三处 `let Some(m) = acpi::summary().and_then(|s| s.madt) else`：
   `main.rs:424`（键盘）、`main.rs:446`（鼠标）、`ktests/driver/driver.rs:10`。无 MADT 时各自返回，不 panic。

**所以「无 ACPI 能否启动」是可实测的问题，不是设计上的不可能。**

### 1.3 更正二：要的不是 Linux boot protocol，是 **PVH ELF Note**（实测）

本 ADR 初稿写「Firecracker 走 Linux boot protocol」。**这句也不准确。**

实测（本机 QEMU 9.2）：

```
$ qemu-system-x86_64 -M microvm -m 512M -kernel target/x86_64-unknown-none/debug/aurora-kernel …
qemu-system-x86_64.exe: Error loading uncompressed kernel without PVH ELF Note
```

**QEMU 明确要 PVH ELF Note。** 也就是说：

- guest 必须带一个 `XEN_ELFNOTE_PHYS32_ENTRY` 类型的 ELF note，指明 32 位入口；
- 该入口处 `%ebx` 指向 **`hvm_start_info`** 结构（Xen 公共头 `arch-x86/hvm/start_info.h`）：

```text
 0  magic          XEN_HVM_START_MAGIC_VALUE
 4  version        当前 1，新版本向后兼容
 8  flags          SIF_xxx
12  nr_modules
16  modlist_paddr
24  cmdline_paddr 零结尾 ASCII 命令行
32  rsdp_paddr    RSDP 的物理地址（可能为 0 = 不提供）
40  memmap_paddr  内存图（version ≥1）
48  memmap_entries
52  reserved
```

**注意 `rsdp_paddr` 是标准字段** —— 如果宿主机（Firecracker）不填，它就是 0，
那正是 §1.2 说的「无 ACPI」情形。

### 1.4 QEMU `microvm` 是可用验证台，但需要 PVH 支持

本机 `qemu-system-x86_64 -M help` 有 `microvm`。它要求 PVH ELF Note（§1.3），
**这与 Firecracker 的入口要求是同一族**（Firecracker 同样接受带 PVH note 的 ELF）。

但两者仍不等价：

| 项 | QEMU microvm | Firecracker |
|---|---|---|
| 内核格式 | 带 PVH note 的 ELF | 同族 |
| ACPI | 可 `acpi=on` 提供 RSDP | **不提供** |
| 设备 | virtio-mmio 可用 | virtio-mmio |
| 用途 | 可验「PVH 入口 + 无 ACPI」 | 真实目标 |

### 1.5 Firecracker 本身未安装

`Get-Command firecracker` 与 `C:\firecracker\firecracker.exe` 都不存在。**外部条件。**

## 2. 工作量估计

| # | 切片 | 前提 |
|---|---|---|
| 1 | **PVH ELF Note + `hvm_start_info` 入口**：加一个 32 位 stub，读 `%ebx`、解析 memmap/cmdline/rsdp，再跳现有 64 位 `kmain` | 无 |
| 2 | **无 ACPI 降级路径**：MADT 缺失时键盘/鼠标各自返回（已如此），但要显式日志标 `acpi=absent` | 依赖 1 |
| 3 | **virtio-mmio 传输层** | 独立，但需 `DriverCtx` 支持 MMIO 资源 |
| 4 | **Firecracker 验证** | 外部条件（未安装） |

**第 1 条是本片真正的技术内容**：它不是「改个配置」，而是**加一个新的启动入口**，
与 Limine 的 `kmain` 并存。这属于「新增启动路径」，按协议要先裁决。

## 3. 本 ADR 的建议（不是裁决）

**先做第 1 条，用 QEMU `microvm` 验证**。理由：

- 它不需要 Firecracker 安装，本机 QEMU 就能验；
- PVH note 是标准约定（Xen 公共头），不是 QEMU 私有；
- 它暴露真实设计问题（两个启动入口如何共存、`hvm_start_info` 与 Limine 响应如何统一成一份内存图），
  而不是「装个软件」；
- 第 2/3 条都以它为落脚点。

**不建议现在做 3**：`virtio-mmio` 要改 `DriverCtx` 的资源获取路径，是硬约束 3 的范围，需独立 ADR。

## 4. 未决（需使用者裁决）

1. **是否允许新增第二条启动入口**（PVH）与 Limine 并存？这是本 ADR 的核心问题。
2. 内存图如何统一：`hvm_start_info.memmap` 与 Limine `memmap` 是两种格式，
   要么在入口处转换，要么让 `mm` 接受两种输入。前者更小，后者要改 `mm`（硬约束 1 禁止）。
3. `virtio-mmio` 是否独立 ADR（涉及 `DriverCtx`）。
4. Firecracker 何时安装（外部条件）。

## 5. 本片没有做的

- **没有实现 PVH 入口**；
- **没有跑通 microvm**（实测只做到「QEMU 报错要求 PVH note」这一步）；
- 没有安装 Firecracker；
- 没有改任何内核代码（只给 `tools/aurora.py` 加了 `AURORA_MACHINE` 环境变量开关，默认行为不变）。

权威参考：Firecracker `docs/getting-started.md`（`kernel_image_path`/`boot_args`）、
`docs/design.md`（设备模型，**无 ACPI**）；Xen `xen/include/public/arch-x86/hvm/start_info.h`（`hvm_start_info` 布局）；
QEMU 实测报错原文（§1.3）。
