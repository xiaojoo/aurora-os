# Aurora OS 开发计划与 GPU 验证记录

原始分析基于 [Aurora OS](https://github.com/xiaojoo/aurora-os) 的 `main` 分支 `ecee4d84`、ADR-903 和本机 QEMU 环境。后续实测按日期列在附录 A。

> **G7 内核复核（2026-12-31）**　Aurora 在同一内核和启动盘上完成 GL 与 2D 对照。GL 两组能力与 A.15 宿主录制相符，2D 零请求。两卡均完成复位和资源回收。A.16 提供八次启动的只读复查命令。系统矩阵中断，两项同 ELF 复测另计。3D 绘制与硬件加速仍待验证。

> **G6 复验（2026-12-31）**　`gpu-async` 已在 QEMU 桌面验证双缓冲换帧与显存不足回退。
> 附录 A.11 分列 17 轮历史重放、当前版 4 轮 KVM 复测和独立探针的万次换帧。
> A.12 补充两款卡各 10,000 次完整桌面换帧。客户机资源计数稳定，宿主 RSS 后段持平，长帧与磁盘记录集中在相同区间。
> A.13～A.14 对照根卷读取和串口开销。复用组两卡的 P95 均低于 282 毫秒，同拍晚发故障可能漏报，工作区内核仍独立探测。
> 拖窗、悬停与单资源同步压力结果见 A.8～A.10。第十三节保留原始基线。

> **核对状态（2026-12-30 审查）**：本计划的方向与源码事实总体一致、总体可行；但上一版若干结论需要更正——最主要的是 §13 的「静态检查 56/56」与 `H:\plan\.refs` 日志（实际 53 ok / 3 FAIL）不符，以及 `virtio.rs handshake()` 的描述偏轻（实际上不接受任何特性）。已在 §2.1、§2.2、§5.1～§5.4、§11、§12、G0、G3、G5、G10、§13 就地修订（以「⚠️ 修订/补充/核对」标出），完整核对记录见文末 **附录 A**。

---

# 一、Aurora OS 当前处于什么水平

## 1.1 总体判断

Aurora OS 已经越过了传统教学操作系统阶段，进入了**具备自主内核、基础用户空间、自研桌面和持久化文件系统的通用操作系统原型阶段**。

目前最值得肯定的是，项目已经建立了比较完整的工程基础。

- 自研 Rust 内核
- x86-64 多核支持
- 用户态与内核态隔离
- ELF 程序装载
- 自研 AuroraFS 文件系统
- 自研 AUI 图形框架
- 自研桌面环境
- 多种存储和网络驱动
- BusyBox 与 musl 移植
- 系统安装器和软件包格式
- 大量自动化测试和故障验证

这意味着后续可以在现有架构上持续发展，无须推倒重来。

但距离 Windows、Linux、macOS 这类主流操作系统，仍然存在几个数量级的工程差距，尤其集中在硬件生态、应用兼容性、图形加速、长期稳定性和真实设备验证方面。

## 1.2 各子系统成熟度评估

以下百分比是我根据源码覆盖范围、产品路径和验证情况给出的**工程成熟度估计**，参照目标是可供普通用户日常使用的桌面操作系统，不是代码完成率。

| 子系统 | 当前成熟度估计 | 当前水平 | 主要缺口 |
|---|---:|---|---|
| 启动与引导 | 75% | UEFI、Limine、磁盘启动 | 真机兼容、启动恢复 |
| 内存管理 | 55% | 页管理、地址空间、映射 | 回收、碎片、换页 |
| 进程与线程 | 55% | 多进程、多线程、信号 | 调度策略、同步原语 |
| SMP 多核 | 50% | 多核启动与基础调度 | 负载均衡、迁移、亲和性 |
| 系统调用 | 45% | 自有 ABI 已形成 | POSIX、Linux ABI 完整性 |
| 文件系统 | 40% | AuroraFS、FAT、COW | 大容量、缓存、权限 |
| 存储驱动 | 60% | AHCI、NVMe、VirtIO | 真机兼容、异常恢复 |
| 网络协议栈 | 40% | TCP/IP 基础能力 | 完整 Socket、IPv6、Wi-Fi |
| USB | 15% | xHCI 控制器基础 | 设备枚举、HID、存储 |
| 音频 | 10% | HDA 控制器探测 | PCM、混音、实际播放 |
| 图形界面 | 60% | AUI、自研桌面、多种应用 | 独立窗口服务、成熟交互 |
| GPU 加速 | 5% | 显卡识别与模式探测 | 显示驱动、硬件渲染 |
| 应用生态 | 15% | BusyBox、musl、原生应用 | SDK、浏览器、第三方软件 |
| 软件包管理 | 30% | aurpkg、安装事务 | 依赖、升级、卸载、仓库 |
| 安全体系 | 35% | 能力句柄、签名基础 | 用户隔离、生产信任链 |
| 电源管理 | 15% | ACPI 部分能力 | 睡眠、唤醒、功耗管理 |
| 真机适配 | 5% | QEMU 为主 | 实际硬件验证 |
| 工程质量 | 70% | 自动门禁、ADR、测试矩阵 | 全链稳定性、长期压力 |

**综合判断，距离一个可日常使用的自主桌面操作系统，大致处于 30%～40% 的工程成熟阶段。**

其中，内核和工程基础明显领先于硬件生态与应用生态。

---

# 二、当前项目真正需要优先解决的问题

## 2.1 文件系统容量是当前最严重的产品瓶颈之一

当前代码中存在以下限制。

| 项目 | 当前限制 |
|---|---:|
| AuroraFS 分配器覆盖块数 | 2048 块 |
| 每块大小 | 512 B |
| 当前 mkfs 支持的 AuroraFS 卷容量 | 1 MiB |
| 单文件共享写缓存 | 64 KiB |
| 软件包安装入口大小 | 64 KiB |
| 当前动态 musl libc | 823,472 B（ADR-899 记录；主仓当前 `build/s5-dyn/libc.so` 为 823,456 B，接入时以实际构建产物为准） |
| 当前 BusyBox | 451,312 B |

这意味着仅仅把动态 libc 和 BusyBox 同时放进当前 AuroraFS 卷，就已经超过容量。

相关源码：

- [AuroraFS mkfs](/H:/plan/aurora-os/crates/aurorafs-mkfs/src/lib.rs)
- [AuroraFS 写缓存](/H:/plan/aurora-os/kernel/src/filesystem/aurorafs_writebuf.rs)
- [软件包安装接口](/H:/plan/aurora-os/kernel/src/sched/store_abi.rs)

> ⚠️ 核对（2026-12-30）：上表常量均已在源码核实：`aurorafs-mkfs/src/lib.rs:24-28` 为 2048 块 × 512 B（1 MiB）；`aurorafs_writebuf.rs` `MAX_CACHED_FILE_BYTES = 65536`；`store_abi.rs` `STORE_PKG_MAX = 65536`；`kernel/fixtures/busybox.elf` 为 451,312 B。另需更新现状：AuroraFS 可写根、盘根 PID1 自启、`fsync` 与 `.aurpkg` 安装事务已在 `aurorafs-rw` 特性档落地并跑通（ADR-885～903），**默认 live 根仍是只读 FAT32**；1 MiB 卷容量与 64 KiB 单文件写缓存限制仍然成立（ADR-899 记录：含 `libc.so` 的 1 MiB 卷余量约 312 块，放不下占 605 块的 BusyBox，用例因此跳过落盘步骤）。

### 建议升级目标

| 阶段 | 卷容量验收目标 | 单文件验收目标 |
|---|---:|---:|
| 第一阶段 | 1 GiB | 256 MiB |
| 第二阶段 | 64 GiB | 8 GiB |
| 第三阶段 | 1 TiB | 128 GiB |
| 长期 | 64 位寻址与可扩展容量 | 由磁盘格式确定 |

需要完成：

- 分组式空间分配器
- 多级或分段分配位图
- Extent 文件区间映射
- 大文件分段读写
- 页缓存 Page Cache
- 脏页后台回写
- 文件权限和所有者
- 文件系统在线检查与离线修复
- 磁盘格式版本管理与迁移
- 空间不足时的事务回滚
- 流式软件包安装
- 真实掉电恢复测试

**这项工作与 GPU 开发可以并行，但必须在移植 Mesa 和大型桌面应用之前完成。**

---

## 2.2 补齐通用操作系统的内核能力

当前内核已经具备不少基础能力，最新版本也已接入文件映射、动态装载、信号处理等功能。下一步应该围绕真实应用需求完善。

| 模块 | 需要增加或完善的功能 | 验收目标 |
|---|---|---|
| 内存分配 | Buddy、Slab、页回收、碎片治理 | 长时间运行后仍可稳定分配 |
| 虚拟内存 | 按需分页、COW、共享映射 | 大型应用正常运行 |
| 调度器 | 多级优先级、CPU 迁移、负载均衡 | 多核负载分布合理 |
| 内核工作机制 | 内核线程、Work Queue、延迟任务 | 耗时工作脱离中断上下文 |
| 同步机制 | Futex、条件变量、等待集合 | pthread 类应用可运行 |
| 事件机制 | poll、select、epoll 类能力 | 网络和 GUI 事件循环可用 |
| 终端 | TTY、PTY、termios、进程组 | vi、交互式 Shell 可用 |
| 时间系统 | 高精度定时器、睡眠、超时 | 稳定动画与音频调度 |
| 进程管理 | 完整退出回收、资源限制 | 应用崩溃后资源可回收 |
| 可观测性 | Trace、性能计数、崩溃报告 | 可定位性能瓶颈 |

这里建议保留现有内核架构，通过独立阶段逐步替换瓶颈实现。

尤其不要因为开发 GPU 驱动，同时重写内存管理、调度器、中断系统。

> 核对（2026-12-30）：`kernel/src/sched/user.rs` 号表当前确实没有 futex、poll/select/epoll、TTY/PTY/termios 相关调用；`driver/hda.rs` 只有控制器探测、`driver/xhci.rs` 只有控制器基础。上表缺口判断与源码一致。

---

## 2.3 硬件驱动体系

要成为主流操作系统，硬件适配是长期工作量最大的部分之一。

### 推荐驱动开发优先级

| 优先级 | 驱动 | 目标 |
|---|---|---|
| P0 | VirtIO-GPU | QEMU 图形输出与加速 |
| P0 | USB xHCI | USB 设备枚举与热插拔 |
| P0 | USB HID | 键盘、鼠标、触摸板 |
| P0 | Intel HDA | 真实音频播放 |
| P0 | NVMe、AHCI | 真机存储稳定性 |
| P1 | USB Mass Storage | U 盘和移动硬盘 |
| P1 | Intel、Realtek 有线网卡 | 主流有线网络 |
| P1 | ACPI 电源管理 | 关机、重启、休眠 |
| P1 | Intel 核显 | 首批真机图形支持 |
| P1 | Wi-Fi | 无线联网 |
| P2 | AMDGPU | AMD 图形硬件 |
| P2 | 蓝牙 | 键鼠与音频 |
| P2 | 摄像头 | UVC 视频采集 |
| P2 | NVIDIA | 独立显卡支持 |

同时建设统一的设备管理框架：

```text
Device Manager
    ├── PCI / PCIe
    ├── USB
    ├── ACPI
    ├── Device Registry
    ├── Driver Binding
    ├── DMA Management
    ├── Interrupt Management
    ├── Hotplug
    ├── Power Management
    └── Device Recovery
```

这套框架应建立在现有 `DriverCtx`、设备注册表、资源台账之上。

---

## 2.4 应用生态与 Linux 兼容性

我建议 Aurora OS 同时发展两条应用路线。

### 路线 A：原生 Aurora 应用

```text
Aurora Application
        ↓
Aurora SDK
        ↓
AUI / Audio / Network / Filesystem
        ↓
Aurora Native ABI
        ↓
Aurora Kernel
```

主要发展：

- Rust 原生 SDK
- C/C++ SDK
- AUI 应用框架
- 原生软件包
- 原生窗口协议
- 原生设备与系统服务接口

### 路线 B：Linux 应用兼容

```text
Linux ELF Application
        ↓
Linux ABI Compatibility Layer
        ↓
Aurora Kernel Services
```

按照兼容等级逐步实现。

| 等级 | 验收目标 |
|---|---|
| L0 | 未修改的静态 Linux ELF Hello World |
| L1 | 常用命令行程序 |
| L2 | BusyBox、Shell、文本编辑器 |
| L3 | 动态链接程序、pthread、网络应用 |
| L4 | SDL、图形应用、开发工具 |
| L5 | 浏览器、办公软件等复杂应用 |

当前已经完成的移植版 musl 和 BusyBox 是非常好的起点，但还不能据此认定具备通用 Linux 二进制兼容能力。

长期来看，应用生态决定用户是否愿意真正使用这个系统。

---

## 2.5 桌面系统需要进一步服务化

当前 AUI 桌面已经有相当好的视觉基础，但架构上还有一个重要问题。

**当前主要桌面运行在内核中。**

相关代码位于：

- [kernel/src/main.rs](/H:/plan/aurora-os/kernel/src/main.rs#L4307)
- [aui-desktop](/H:/plan/aurora-os/crates/aui-desktop/src/lib.rs)
- [aui-compositor](/H:/plan/aurora-os/crates/aui-compositor/src/lib.rs)

建议最终发展为以下架构。

```text
用户空间 Ring 3
┌───────────────────────────────────────────┐
│ 文件管理器  浏览器  终端  设置  音乐播放器 │
├───────────────────────────────────────────┤
│             Aurora Desktop Shell          │
├───────────────────────────────────────────┤
│             Window Manager                │
├───────────────────────────────────────────┤
│             AUI Compositor                │
├───────────────────────────────────────────┤
│        Graphics Runtime / Mesa            │
└─────────────────────┬─────────────────────┘
                      │
              Display / GPU ABI
                      │
内核空间 Ring 0        ↓
┌───────────────────────────────────────────┐
│ Surface / Buffer / Fence / Display        │
├───────────────────────────────────────────┤
│ VirtIO-GPU / Intel / AMD / Framebuffer    │
└───────────────────────────────────────────┘
```

最终目标：

- 桌面崩溃可以单独重启。
- 单个应用崩溃不会影响其他应用。
- 每个窗口拥有独立的表面。
- 合成器统一负责缩放、透明、动画和窗口叠加。
- GPU 驱动异常时可以降级运行。
- 内核只承担硬件管理、资源隔离与必要的调度。

---

# 三、GPU 加速专项分析

这是本次方案的重点。

## 3.1 当前 GPU 代码到底做到了哪一步

我核对了以下文件。

| 当前文件 | 已实现能力 |
|---|---|
| [display/gpu.rs](/H:/plan/aurora-os/kernel/src/display/gpu.rs) | GPU 类型识别、显示模式验证、PCI 探测 |
| [display/frame.rs](/H:/plan/aurora-os/kernel/src/display/frame.rs) | Framebuffer、双缓冲、脏行更新 |
| [display/surface.rs](/H:/plan/aurora-os/kernel/src/display/surface.rs) | 图形表面分配与生命周期 |
| [display/submit.rs](/H:/plan/aurora-os/kernel/src/display/submit.rs) | 用户态表面提交、矩形验证 |
| [driver/virtio.rs](/H:/plan/aurora-os/kernel/src/driver/virtio.rs) | VirtIO 通用传输与队列基础 |
| [driver/mod.rs](/H:/plan/aurora-os/kernel/src/driver/mod.rs) | MMIO、DMA、IRQ 管理 |
| [aui-render](/H:/plan/aurora-os/crates/aui-render) | CPU 软件绘制 |
| [aui-compositor](/H:/plan/aurora-os/crates/aui-compositor) | 软件合成与提交接口 |
| [VirtIO-GPU 驱动设计](/H:/plan/aurora-os/docs/hardware/display/VirtIO-GPU驱动设计.md) | 尚未实施的驱动设计 |

### 当前实际渲染流程

```text
AUI 桌面
    ↓
CPU 计算像素
    ↓
CPU 绘制文字、窗口、图标
    ↓
内存 Back Buffer
    ↓
CPU 搬运脏行
    ↓
UEFI Framebuffer
    ↓
显示器
```

目前绘制窗口、阴影、渐变、透明效果和文字等操作主要由 CPU 完成。

### 当前能力清单

| GPU 功能 | 状态 |
|---|---|
| PCI 显卡识别 | ✅ 已实现 |
| VirtIO-GPU PCI ID 识别 | ✅ 已实现 |
| Framebuffer 显示 | ✅ 已实现 |
| 软件双缓冲 | ✅ 已实现 |
| 脏矩形更新 | ✅ 已实现部分路径 |
| 图形 Surface | ✅ 已实现 |
| VirtIO-GPU 命令队列 | ❌ |
| GPU 资源创建 | ❌ |
| GPU Scanout | ❌ |
| GPU Fence | ❌ |
| 硬件光标 | ❌ |
| GPU 窗口合成 | ❌ |
| GPU 纹理管理 | ❌ |
| OpenGL | ❌ |
| Vulkan | ❌ |
| 真机 GPU 加速 | ❌ |

另外，当前任务监视器中的部分 GPU 数据仍属于演示数据，后续应该接入真实驱动统计。

---

# 四、GPU 加速技术路线选择

## 4.1 可选择的技术方案

| 方案 | 开发难度 | 能力 | 推荐程度 |
|---|---|---|---|
| 继续优化 CPU Framebuffer | 低 | 软件绘制优化 | 保留 |
| VirtIO-GPU 2D | 中 | 独立显示资源与提交 | ★★★★★ |
| VirtIO-GPU + VirGL | 高 | 虚拟 GPU 3D 加速 | ★★★★★ |
| VirtIO-GPU + Venus | 很高 | Vulkan 虚拟化 | ★★★★ |
| Intel 核显原生驱动 | 极高 | 真机显示与加速 | ★★★★ |
| AMDGPU 原生驱动 | 极高 | 真机显示与加速 | ★★★ |
| NVIDIA 原生驱动 | 极高 | 真机显示与加速 | ★★ |
| 完全自主开发 OpenGL/Vulkan 实现 | 极高 | 完整图形 API | 前期不建议 |

## 4.2 推荐总体路线

```text
当前 CPU Framebuffer
          │
          ▼
第一阶段：统一显示输出层
          │
          ▼
第二阶段：VirtIO-GPU 2D
          │
          ▼
第三阶段：硬件光标、局部更新、资源同步
          │
          ▼
第四阶段：用户态窗口合成器
          │
          ▼
第五阶段：VirGL 硬件绘制
          │
          ▼
第六阶段：Mesa + OpenGL ES
          │
          ▼
第七阶段：Venus + Vulkan
          │
          ▼
第八阶段：Intel / AMD 原生显卡驱动
```

其中需要明确区分三个里程碑。

| 里程碑 | 实际含义 |
|---|---|
| GPU 显示驱动完成 | OS 能够创建显示资源并控制屏幕输出 |
| GPU 硬件渲染完成 | GPU 实际执行绘制、纹理和合成命令 |
| GPU 应用生态完成 | 第三方应用能够调用 OpenGL、Vulkan |

VirtIO-GPU 2D 主要解决显示输出问题，真正的硬件绘制加速需要进一步接入 VirGL 或其他硬件渲染后端。

---

# 五、现有 GPU 设计文档需要修正的地方

仓库已经有一份 VirtIO-GPU 驱动设计，可以继续使用，但部分前提已经过期，另有一些协议细节需要修正。

## 5.1 PCI 设备识别

此前在本机 QEMU 11.1.0 中读取到的设备布局如下。

| 设备 | PCI ID | Class | BAR 布局 |
|---|---|---|---|
| 标准 VGA | `1234:1111` | `0300` | BAR0 16 MiB |
| virtio-vga | `1af4:1050` | `0300` | BAR0 8 MiB、BAR2 16 KiB、BAR4 4 KiB |
| virtio-gpu-pci | `1af4:1050` | `0380` | BAR1 4 KiB、BAR4 16 KiB |

需要注意：

- 两种 VirtIO 显示设备具有相同 PCI ID。
- `virtio-gpu-pci` 在该环境中没有 BAR0。
- 现有 `probe_device()` 依赖 BAR0，无法完整覆盖该形态。
- 设备控制寄存器应通过 PCI Capability 解析定位。
- 不能把某个固定 BAR 编号写死在驱动里。

以上数据是设备枚举结果，尚未验证 Aurora 驱动启动后能否成功接管。

> ⚠️ 修订（2026-12-30 复核）：用主仓 `.tools/qemu` 的 QEMU 11.1.0（`-machine q35 -vga none -device <dev> -qmp tcp:...` + QMP `human-monitor-command: info pci`）复核，三种设备的 PCI ID、Class 与 BAR **编号**与上表一致：标准 VGA `1234:1111` class `0300` BAR0；virtio-vga `1af4:1050` class `0300` BAR0/BAR2/BAR4；virtio-gpu-pci `1af4:1050` class `0380` BAR1/BAR4（无 BAR0）。`info pci` 对未映射 BAR 不打印长度，表中 BAR 尺寸沿用先前枚举记录，驱动探针落日志时需再核对。Windows 打包 QEMU 11.1.0 `-device help` 已确认提供 `virtio-gpu-pci`、`virtio-vga`、`virtio-gpu-gl-pci`、`virtio-vga-gl`；WSL 内 QEMU 是 10.2.1。

**结构化复核（2026-12-31，更新上方旧记录）**　G0 的两端 `query-pci` 均读到标准 VGA 的 BAR0 16 MiB、BAR2 4 KiB、ROM BAR6 64 KiB；virtio-vga 除表内三项外另有 ROM BAR6 64 KiB；virtio-gpu-pci 只有表中 BAR1 和 BAR4。两端三个设备的地址字段均为 `-1`（固件尚未分配），不能作运行时基址。原表 ID、class 和列出的尺寸均匹配；标准 VGA 的 BAR2 和 ROM 不作为跨版本必需窗口。

## 5.2 VirtIO 握手必须升级

⚠️ 修订：当前 `virtio.rs` 的通用 `handshake()` **实际上不接受任何设备特性**——`CC_GF` 写入 `driver_feature = 0`，而且只写 feature word 0（sel=0），连 `VIRTIO_F_VERSION_1`（bit 32，在 word 1）也没有协商（`kernel/src/driver/virtio.rs:620-690`）。现代 VirtIO 设备要求 `VERSION_1`，GPU 接入必须先实现完整的 64 位（两页）特性协商、`FEATURES_OK` 复读校验与必需特性缺失拒绝（G1 已列出，应作为 G1 的首个验收项）。

GPU 现代设备路径应明确协商：

```text
VIRTIO_F_VERSION_1
VIRTIO_GPU_F_VIRGL
VIRTIO_GPU_F_EDID
VIRTIO_GPU_F_RESOURCE_UUID
VIRTIO_GPU_F_RESOURCE_BLOB
VIRTIO_GPU_F_CONTEXT_INIT
```

首期只启用实际具备实现能力的必需特性，其他特性逐阶段开放。

## 5.3 VirtIO-GPU 队列结构

标准 GPU 设备有两个队列。

```text
Queue 0 → controlq
Queue 1 → cursorq
```

显示配置变更通过设备配置空间的 `events_read` 和 `events_clear` 处理。

旧设计中提及的独立 GPU `eventq` 不应加入实现。

> ⚠️ 补充：旧设计文档 §3.1 的 `hdr = { type u32, flags u32, fence_id u64, ctx_id u32, padding u32 }` 只有 20 字节，与协议不符；正确布局是 G2 中的 24 字节 `GpuCtrlHeader`（`ring_idx: u8 + padding[3]`），与 `.refs/virtio_gpu.h` 的 `struct virtio_gpu_ctrl_hdr` 一致。旧文档的 20 字节写法应作废。

## 5.4 当前驱动容量已经变化

| 参数 | 旧设计记录 | 当前源码 |
|---|---:|---:|
| MMIO_SLOTS | 8 | 16 |
| DMA_SLOTS | 8 | 16 |
| 小对象堆分界 | 2048 B | 2048 B |
| 整体堆窗口 | 旧描述不完整 | 4 MiB |
| Surface 数量 | — | 20 |
| 单 Surface 最大尺寸 | — | 1280×800 |
| 单 Surface 最大页数 | — | 1000 |
| QMP 截图 | 待建设 | 已有实现 |

因此，第一轮 GPU 开发不需要直接扩大全部驱动容量。应该先测量实际占用，按证据调整。

> ⚠️ 核对（2026-12-30）：`MMIO_SLOTS = DMA_SLOTS = 16` 见 `driver/mod.rs:42,49`；`LARGE_MAX = 2048` 见 `driver/mod.rs:37`；堆窗口 4 MiB 见 `memory/heap.rs:30`；Surface 上限 20 / 1280×800 / 1000 页见 `display/surface.rs:28,32,36`；`SYS_DISPLAY_PRESENT = 95` 见 `sched/user.rs:443`；`qmp_screendump()` / `ppm_read()` 见 `tools/aurora.py:19830,19936`。旧设计文档表里 MMIO/DMA 为 8 的记载已过期。

## 5.5 当前有两条显示路径

第一条是 Live 桌面。

```text
desktop_ui_loop()
    → Desktop::render()
    → FrameTarget
    → Frame::present()
```

第二条是 Ring 3 应用程序。

```text
auicalc
    → SYS_DISPLAY_PRESENT (95)
    → sys_display_present()
    → present_rects()
    → Frame::put_raw()
```

两条路径都必须纳入 GPU 接入计划。

只修改 `Frame::present()` 会遗漏部分直接写入和用户态提交场景。

---

# 六、GPU 最终架构设计

## 6.1 整体图形栈

```text
┌──────────────────────────────────────────────┐
│                Applications                  │
│  Desktop / Browser / Games / Video / Tools   │
├──────────────────────────────────────────────┤
│                  AUI SDK                     │
├───────────────────────┬──────────────────────┤
│    AUI Renderer       │  OpenGL / Vulkan     │
├───────────────────────┴──────────────────────┤
│               AUI Compositor                 │
│ Window / Layer / Damage / Animation / Cursor │
├──────────────────────────────────────────────┤
│             Graphics Runtime                 │
│  Context / Texture / Pipeline / Command      │
╞══════════════════════════════════════════════╡
│           Display ABI / GPU ABI              │
╞══════════════════════════════════════════════╡
│              Graphics Core                   │
│ Buffer / Surface / Fence / Submit / Scanout  │
├────────────┬────────────┬──────────┬─────────┤
│Framebuffer │ VirtIO-GPU │ Intel    │ AMD     │
├────────────┴────────────┴──────────┴─────────┤
│          PCI / DriverCtx / DMA / IRQ         │
└──────────────────────────────────────────────┘
```

## 6.2 建议目录结构

以下均为未来编码规划，当前未创建。

```text
kernel/src/
├── display/
│   ├── mod.rs
│   ├── frame.rs             # 保留现有软件输出
│   ├── gpu.rs               # 设备识别与模式
│   ├── surface.rs           # Surface 生命周期
│   ├── submit.rs            # 用户态提交
│   ├── output.rs            # 统一显示输出
│   ├── mode.rs              # 分辨率与显示模式
│   ├── damage.rs            # 脏矩形管理
│   ├── buffer.rs            # 显示缓冲对象
│   ├── fence.rs             # 同步与完成状态
│   ├── cursor.rs            # 软件/硬件光标
│   └── stats.rs             # 图形性能统计
│
├── driver/
│   ├── mod.rs
│   ├── virtio.rs
│   ├── virtio/
│   │   ├── transport.rs     # 共用 PCI transport
│   │   ├── queue.rs         # Split Virtqueue
│   │   └── gpu/
│   │       ├── mod.rs
│   │       ├── protocol.rs  # 命令编码与解析
│   │       ├── device.rs    # 设备初始化
│   │       ├── control.rs   # controlq
│   │       ├── cursor.rs    # cursorq
│   │       ├── resource.rs  # GPU 资源
│   │       ├── scanout.rs   # 输出绑定
│   │       ├── transfer.rs  # 数据搬运
│   │       ├── virgl.rs     # 3D 命令
│   │       ├── blob.rs      # Blob 资源
│   │       └── recovery.rs  # 超时与恢复
│   │
│   ├── intel_gpu/
│   └── amd_gpu/
│
└── ktests/
    └── display/
        ├── gpu.rs
        ├── virtio_gpu.rs
        ├── gpu_resource.rs
        ├── gpu_present.rs
        ├── gpu_fence.rs
        └── gpu_recovery.rs
```

用户态后续规划：

```text
crates/
├── aui-core/
├── aui-render/
├── aui-compositor/
├── aui-desktop/
├── aui-gpu/
├── aurora-graphics/
└── aurora-gpu-abi/

user/
├── display-server/
├── compositor/
├── desktop-shell/
├── gpu-service/
└── gpu-demo/

tools/
├── gpu_probe.py
├── gpu_matrix.py
├── gpu_screenshot.py
├── gpu_bench.py
└── gpu_trace.py
```

这些模块按实际调用需求逐步建立，不提前创建空模块和空接口。新 crate、系统调用、锁序调整按当前仓库的 ADR 机制单独裁决。

---

# 七、GPU 完整编码计划

建议拆成 **12 个开发阶段，G0～G11**。

## G0：建立 GPU 测试基线

**预计工作量：3～5 人日**

### 修改范围

```text
tools/aurora.py
tools/gpu_probe.py
tools/gpu_matrix.py
tools/gpu_screenshot.py
kernel/src/ktests/display/gpu.rs
```

### 编码任务

- [x] 增加独立显卡配置选择。下方三项仅指 `gpu_matrix.qemu_extra` 配置及设备识别，非引导、接管或显示验收。
- [x] 保留现有默认 QEMU 参数。省略 `--gpu` 时，改造前与当前 7 组命令的 182 个参数元素按位置完全相同，含程序名。见下方历史回放。
- [x] 支持标准 VGA。
- [x] 支持 virtio-vga。
- [x] 支持 virtio-gpu-pci。
- [x] 检测 QEMU 是否列出 VirGL 设备与 GTK。实际设备能力另由 A.15 验证。
- [x] 通过 QMP 获取 PCI ID、class、BAR。见下方 G0 设备识别与 §5.1。
- [x] 复用现有 `qmp_screendump()` 和 `ppm_read()`。独立显卡截图指定 `aurora-gpu` 的显示头 0，离线输入只验证图像内容。
- [x] 建立固定颜色、几何、脏区测试图案。G0 三色带、D2 绿块和独立 G4 双帧已有逐像素判据。普通双帧的 QEMU 刷新范围已实测，详见下文。
- [ ] 记录软件渲染的帧时间基线。2026-12-31 已有[宿主全屏样例](../aurora-os/crates/aui-host/examples/software_frame.rs)与[逐样本复算](gpu-review/audit_software_frame.py)。WSL x86_64 release，1280×800，暗色、外部光标，预热 20 帧后取 200 帧；首份 `frames.csv` 的纯 `Desktop::render` P50/P95/P99 为 15.585/16.302/17.597 ms，不含设备提交。同期 `bad.csv` 在样本 7 已有 60 个像素不符，该轮排除。独立 `diag-flip.csv` 仅末帧 1 像素错，采样器与审计器均拒绝；额外正常轮也出现偏差（`diag-normal.csv` 第 137 帧 37 像素），未归因。保留待复验，不与 A.12 设备完成间隔混用。

**G0 默认 QEMU 参数历史回放（2026-12-31，Windows Python 3.12.10）**　子仓浅克隆的 `ecee4d84d3e2ee825898037ee9712b59fea37b51` 对应附录 A 的基线，尚无 `run --gpu`、`gpu_matrix.py` 与 `virtio-gpu` 特性。[历史回放](gpu-review/audit_default_qemu.py)从该提交读取 `tools/aurora.py` 和 `kernel/Cargo.toml`，校验两份原始字节的 SHA-256。当前工作树对应摘要前缀为 `3074f4a6c4bf`、`7f30e489cc21`。两版各走 `main → do_run → subprocess.Popen`，使用各自的特性图。固定程序和固件路径、临时输出目录及 PID 67，替代镜像构建，在进程启动前截取完整列表。以下下标从 0 起，路径按 Windows 表示。

| 裸 `run` 的 argv | 两版逐项相同的内容 |
|---|---|
| 0–8 | `test-qemu -M q35 -m 512M -smp 4 -cpu max` |
| 9–10 | `-drive`、`if=pflash,format=raw,readonly=on,file=code.fd` |
| 11–12 | `-drive`、`if=pflash,format=raw,file=run files\ovmf-vars.fd` |
| 13–14 | `-drive`、`format=raw,file=run files\aurora.img` |
| 15–18 | `-serial`、`file:run files\serial.log`、`-device`、`isa-debug-exit,iobase=0xf4,iosize=0x04` |
| 19–23 | `-display none -no-reboot -monitor none` |

- 裸 `run` 由 QEMU 选择默认加速器和显卡。显式 `--accel kvm` 把第 8 项换成 `host`，随后插入 `-accel kvm`。显式 `tcg`、`whpx` 各加一对 `-accel` 参数，CPU 均为 `max`。三组各 26 项。
- `--features framebuffer` 追加 `-vnc 127.0.0.1:5907`，共 26 项。由 `wm` 间接启用时仍为 24 项。`framebuffer,ps2-kbd` 加环境覆盖后为 `pc`、`768M`，VNC 后依次追加 `-vga std` 与 `-qmp tcp:127.0.0.1:4555,server=on,wait=off`，共 30 项。
- 在工作区根设置 `PYTHONUTF8=1`、`PYTHONIOENCODING=utf-8`，依次运行 `python -B doc/gpu-review/audit_default_qemu.py`、`python -B doc/gpu-review/test_audit_default_qemu.py -v`、`python -B aurora-os/tools/test_gpu_qemu.py -v`。历史对照 7/7，[变异测试](gpu-review/test_audit_default_qemu.py)在临时副本改显示后端、追加 `-vga none`、删尾、调序、重复固件盘、改 KVM CPU、漏加或误加 VNC，八次比较均返回 1 且定位到对应下标。[日常回归](../aurora-os/tools/test_gpu_qemu.py) 5/5，含显式 `--gpu std-vga` 对照。

**G0 启动实测（2026-12-31）**　WSL QEMU 10.2.1，从 Git 提交 `ecee4d84` 取出启动器原始字节，在私有挂载中仅替换 `tools/aurora.py`。与本组工作树启动器共用同一内核 ELF `32db1e17b720`、固件和工作目录。用 `/proc` 读取实际 QEMU 子进程的参数，保留程序路径，只统一各次运行的 `ovmf-vars.fd`、`aurora.img` 和 `serial.log` 所在目录。裸 `run` 的 24 项、显式 `--accel kvm` 的 26 项按位置完全一致。四次均由 Bochs `1234:1111` 通过 `t_gpu_probe`，118/118，PASS(33)。逐项篡改和增删、调序共 56 个反例均被拒绝。 WSL 离线对照 7/7，历史测试 3/3，GPU 测试 104/104。本机证据位于 `aurora-os/build/gpu-verify/argv-editor-TrUu6kjp/`，可运行 `python3.12 -B verify_archive.py` 复核。

**本机归档**　本机取证目录 `aurora-os/build/gpu-verify/tab-g0-CIolrDaV/`。历史 WSL 目录已清理，`history/probes.tar.gz` 按原目录名保存上轮日志、脚本与截图。

**G0 像素复查（2026-12-31，仍未通过稳定性验收）**　冻结副本 WSL `/var/tmp/ab-repro.g3fApgvL/`。原版全屏在无指针输入、逐帧清空画布时也会偏差；去掉文件导航接线、恢复原 `lib.rs` 摘要后，循环拖窗仍出现 `edge` 60 像素和 `release` 25 像素差。正常单轮 `run.py --verify` 通过不能消除此记录。

- `probes/repro_blur.rs` 独立使用 512×128 固定输入。只做一次纵向盒式模糊时，在逻辑核 0、8、16、24 均有不一致，例如 `(142,0)` 实际 `ff4e3b22`，参考与 25 点逐一求和均为 `ff4e7d22`。只做横向的首轮四核各 5200 次未见差异。绿色通道推迟移位的临时变体纵向四核各 9000 次通过，但其第三轮全屏仍在 `(350,794)` 出错，故未改公共绘制实现。不能据此判定硬件或编译器故障。
- 参考图生成保持 1280×800、`tick(Some(0))`、外部指针、暗色，坐标依次为 `(222,168)`、`(222,203)`。另用 `naive-paint.rs` 先复制整行或整列，再对每通道独立累加原像素左右或上下各 12 点和中心，边缘重复，`(sum+12)/25`，维持原两轮横纵顺序和圆角蒙版。两帧与滚动算法逐字节相同；按行遍历 ARGB **整字**，从 `cbf29ce484222325` 开始，逐字异或后乘 `100000001b3`（十六进制，模 2⁶⁴）。计时前校验两帧指纹 `615247d74e5fe771`、`b3079c6cb7ae3308`。它能识别参考与样本同时漂移，不是对所有图层的独立实现。两边同翻 `(0,0)` 的旧版反例两次漏报，新增校验后拒绝。
- `retest/default-1.csv` 复算 P50/P95/P99 为 15.616/16.220/16.552 ms；后两轮分别在样本 33、157 首次差 34、35 像素。`default-flip.csv` 仅第 200 帧 `(1279,799)` 差 1 像素，采样、复算均退出 1。保留失败轮，不以一次成功作为稳定基线。
- 仅作诊断的 `RUSTFLAGS='-C target-cpu=native'` 对照：`retest/native-*` 3 轮正常，末帧反例精确拒绝；同二进制 `native-extended/` 再跑 10 轮正常。但拖窗 3 组中仍有 2 组失败，分别为 `release` 1 像素、`start` 47 像素。未改变仓库构建参数，不将此对照当作默认构建通过。

**G0 绿色通道隔离（2026-12-31，输入仍不稳定）**　同一台 i9-14900KF，Windows 原生与 WSL 均用 rustc 1.99.1（LLVM 23.1.1）。本轮 WSL 证据 `/var/tmp/aurora-green.BgvmYooa/`，`evidence.sha256` 344 项；`os` 为冻结工作区，`lab` 才有临时插桩。静态门禁 56/56 与帧稳定性分开判定。

- `trace/frame1.log` 固定 `(222,168)`、逐帧清屏，首帧核对完整指纹。对照每次纵向模糊前后整块像素，以及每次混色的位置、底色、源色和结果。1,200 帧中 12 帧在 `box_blur_v` 输出首次观察到偏差，1 帧在 `MemoryTarget::blend_span` 输出首次观察到偏差；最终整帧不同 7 帧。零基帧 496 的 `(244,773)` 在纵向输入一致时得到 `ff2f9c9b`，25 点独立复算为 `ff2fa39b`，后续混色前已不同。帧 867 的 `(1202,612)` 处 `[1199,1203)` 混色，底色 `ff4668cc`、源色 `142dd4bf` 均与参考一致，实际 `ff4411cb`，独立复算 `ff4470cb`。该帧后面另有纵向差异，不能把最终差异全归给这次混色。从证据根目录执行 `python3.12 -B probes/observe.py trace/frame1.log` 可复算首差。
- 两条路径可分开复现。`baseline/v-*.log` 的 512×128 纵向试验不调用混色；`baseline/blend4-*.log` 仅执行实际 `blend_span`，每次 4 像素，三轮两次失败，分别为 `ffbe4a6b` 对 `ffbe846b`、`ffe383af` 对 `ffe3d1af`。两例与按底色 G=0 计算吻合，这只是数值对照，不证明是哪条指令出错。
- Windows `native/topology.txt` 记录本机逻辑处理器 12、13 属于同一物理核。`native/v3/` 同一程序逐个绑定 32 个逻辑处理器，各最多 3,200 次，仅 12、13 报错。对照 10、12、13、14：`native/full{1,2,3}/` 中 13 三轮全屏均失败，`blend4` 单独混色和 `drag1` 拖窗 `start` 23 像素也在 13 失败，其余三者在这三组试验未见偏差。WSL 的虚拟核编号不能映射为上述编号。
- [独立复现器](gpu-review/green_channel.rs) 用上述三组实际颜色，不链接 Aurora。每通道期望为 `(底色 × (255−A) + 源色 × A + 127) // 255`，常数用 Python 复算。用 `rustc --edition=2021 -O -Dwarnings green_channel.rs` 编译至空目录，在同一平台反复运行同一二进制，失败返回 1。Windows 最终程序 SHA-256 前缀 `1be90623c2d2`，`native/same{1,2,3}/` 换序绑定 14、10、13、12，12 两次失败、13 一次，14 和 10 未复现。一次还出现 `fff1e6d1` 对 `ffe3d1af`，不只绿色异常。故意把首例期望末位翻转，首轮第 0 像素即拒绝。WSL 此独立程序三轮未复现。现有证据不支持把原因限定在 Aurora、WSL 或特定指令，也不足以判定物理故障。
- `final/` 未插桩默认 release（`c2d619c9e8b2`）三轮仅第一轮通过；另两轮首次差异为样本 19 的 62 像素、预热 18 的 60 像素。四轮翻转都拒绝，仅 `flip3.csv` 精确为第 200 帧 `(1279,799)` 一个像素，其余三轮在此前已有差异。`run.py --verify` 单轮通过。未改渲染器、编译选项、指纹或拖窗断言；待在稳定环境验证固定输入、默认全屏与拖窗后，再开新目录跑完整 KVM 矩阵。

**本机逐核复测（2026-12-31）**　`aurora-os/build/gpu-verify/cpu-local.uqC0xkzO/`，13 份证据已核验。Windows CPUID 双读与拓扑一致，LP 12、13 为同一 P 核的 SMT 线程（APIC 48、49），对照 LP 10/11、14/15 属于相邻两核。固定原生程序，逐子进程核对亲和性，串行轮换。独立整数混色每线程 6 轮，只有 13 的第 3 轮报错：`round=15500 index=49596 dst=ffc6a565 src=87fdf8f0 actual=ffe34eaf expected=ffe3d1af`，Python 复算支持期望值；12 本批未复现，不撤销上批错误。纵向模糊每线程 3×3,200 次及 3×9,000 次均未见偏差。本批共 72 轮，仅一轮异常，不是故障概率估计。未发现近 30 天 WHEA-Logger 记录，不能据此排除静默计算偏差。未改固件、调压、系统配置或渲染代码，KVM 稳定性前提仍不满足。

**G0 设备识别（2026-12-31，三卡专项通过）**　Windows QEMU 11.1.0（回环 TCP）和 WSL QEMU 10.2.1（stdio）各运行 4 次无盘 q35，`-S -nodefaults -display none`，由 `gpu_matrix.qemu_extra` 逐次选择设备。`query-status` 为 `prelaunch`，`query-pci` 原始设备身份与窗口逐项匹配，8 次 QEMU 均退出 0。另加一块 `VGA,id=second-gpu` 时，两端均拒绝 `multiple display devices found: 1af4:1050, 1234:1111`。首次 Windows stdio 在 20 秒超时，排除。此处未验证三卡引导、GOP 或显示效果。

[QMP 探针](../aurora-os/tools/gpu_probe.py#L110)检查 BAR 编号、必需窗口尺寸和地址的整数类型，拒绝畸形桥及下挂设备数组。[测试](../aurora-os/tools/test_gpu.py#L92)覆盖 JSON `true`/`1.0` 冒充 BAR1、`4096.0`、`false` 地址、畸形桥及合法桥下设备。隔离副本逐项撤去 5 处检查均检出，其中桥对象变异泄漏 `AttributeError`，其余触发断言。还原后探针 9/9，Windows、WSL 的 `python -B -m unittest discover -s tools -p 'test_gpu*.py'` 各 92/92。另在新盘默认 KVM 启动 118/118 PASS(33)，非完整矩阵。

本机归档 `aurora-os/build/gpu-verify/pci-g0-y2rzdhbp/`，`SHA256SUMS` 28/28，原始回复位于 `windows-tcp/`、`wsl/`。从 `aurora-os` 设 `PYTHONUTF8=1`、`PYTHONIOENCODING=utf-8` 及本机 `AURORA_QEMU`，独占运行 `python -I -B build/gpu-verify/pci-g0-y2rzdhbp/capture.py <新的输出目录>`。WSL `/var/tmp/aurora-g0-access.uX5M9OOu/` 留有 `red-*.log`、`restore-pci.log` 和 `default-run.log`。

**G0 同一显示头与局部刷新（2026-12-31，Windows 离线复核与 WSL KVM 实测）**　独立 `--features virtio-gpu` 的两种 2D 卡经 `do_run → capture_scanout → capture_frames` 取证。首帧前先用 `query-pci` 核对唯一显卡，串口要求 `scanout=0`。两帧分别在 ready 后截图，随后才按 a、b 放行。单用 `--gpu` 的 `capture_adapter` 只查 PCI。G0 下半屏三色带及 D2 左上 64×64 绿块属 framebuffer 图案，独立 G4 使用下述四象限图。

- [截图工具](../aurora-os/tools/gpu_screenshot.py)有无 `--pattern` 均指定同一设备、整数头 0，逐次记录目标。QMP 只认带本次截图 ID 的成功应答，P6 要求单张完整图片。模拟连接已复现并拦截异步事件后误认能力协商回执、错误头、坏分隔符和尾随数据。红蓝交换在 G0 三色带样例首差为 (0,4)。
- [扫描输出](../aurora-os/tools/gpu_scanout.py)按 1280×800 核对红绿蓝白四块、(23,41) 的 64×16 品红标记、次帧 (1001,701) 的 32×32 黑块。普通双帧现也检查完整 QEMU trace，要求资源 1 先整屏后局部各一对 XFER、FLUSH。XFER 只报告资源号，矩形取自 FLUSH。漏项、重复、错位、整屏代替局部、缺新 trace 都应失败。故障档仅保留两次 FLUSH，图像仍须按正常参考判错。
- A.10 归档 `stress-g8WIljIS` 的 `audit.py` 重放通过，清单 85/85 和 48/48。当前工具另读根目录 run-002、005 与 final/run-001、002、003 的 PCI、串口和 10 张 PPM，五对均仅改变上述 1,024 像素，区外各 1,022,976 像素零差。内存交换红蓝 10/10 首差 (0,0)，旧压力 trace 两份通过，错位和截断仍在第 68、20,003 行拒绝。历史普通档没有采集 trace。Windows `python -B -m unittest discover -s tools -p 'test_gpu*.py'` 99/99，含模拟 QMP 及命令分派。设备命令见 [A 线交接](gpu-review/HANDOFF.md)。帧时稳定性仍待验证。
- WSL KVM，virtio-vga 和 virtio-gpu-pci 同一 ELF 166d1537cdfe，均 119/119 PASS(33)。显示头 0 两帧 fence 4006→4008。资源 1 先刷新全屏，再刷新 (1001,701) 的 32×32 区域。跨卡同帧字节相同，逐卡仅 1,024 个像素转黑，区外 1,022,976 个像素零差。改宽为 33 或在末尾多加一次传输都被拒绝。fault-gpu-skip-transfer 仅两次 FLUSH，fence 4005→4006，内核仍为 119/119，宿主在两帧 (0,0) 均发现黑色应为红色，CONTENT-MISMATCH，CLI 1。

### 测试配置

```bash
# 标准 VGA
-vga none -device VGA

# VirtIO VGA 兼容设备
-vga none -device virtio-vga

# 独立 VirtIO GPU
-vga none -device virtio-gpu-pci

# VirGL 加速环境
-vga none -device virtio-gpu-gl-pci -display gtk,gl=on
```

GL 配置需要相应的 QEMU 编译支持和可用图形环境，不能与现有 `-display none` 冲突。

> **环境复核（2026-12-31）**　Windows 的 QEMU 11.1.0 列出 GL 设备及 GTK，A.15 实际采集用 `egl-headless`。
> WSL 的 QEMU 10.2.1 未列出 GL 设备，显示后端只有 `none` 和 `curses`，也没有 `/dev/dri`。不能从这组结果推断它运行了 llvmpipe。
> 早期 `-display none` 下 QMP 曾未截到内核像素。扫描输出和桌面截图需按各自的取证记录验收，能力查询不检查像素。

纯 VirtIO-GPU 档还要独立验证 OVMF、Limine 是否能正常引导及是否提供 GOP 帧缓冲。

### 验收标准

- 三种基础显卡配置均能正确识别。
- 自动检查重复显卡、错误设备和错误输出头。
- 截图能够识别正确图案。
- 故意交换红蓝通道时测试失败。
- 旧默认档运行结果保持一致。

---

## G1：提取共用 VirtIO Transport

**预计工作量：5～8 人日**

### 修改范围

```text
kernel/src/driver/virtio.rs
kernel/src/driver/virtio/transport.rs
kernel/src/driver/virtio/queue.rs
```

### 需要复用的现有实现

```rust
read_caps()
find_cap()
dev_type()
off_in()
setup_vq()
put_desc()
notify_addr()
```

### 编码任务

- [x] 提取 PCI Capability 解析（2026-12-31 已由共用 transport 与宿主用例验收）。
- [x] 支持不同 Capability 位于不同 BAR（2026-12-31 已由跨 BAR 映射与独立句柄断言验收）。
- [x] 验证 BAR 偏移、范围和访问宽度（2026-12-31 已由边界、宽度和回收用例验收）。
- [ ] 提取现代 VirtIO 设备握手流程。
- [ ] 支持 64 位 Feature 协商。
- [ ] 实现共用 Split Virtqueue。
- [ ] 支持描述符链。
- [ ] 支持有界等待与明确的设备访问错误。
- [ ] 实现队列索引回绕。
- [ ] 实现 DMA 分配失败清理。
- [ ] 保持已有 VirtIO Block、Net 行为不变。

### 建议接口

```rust
impl VirtioTransport {
    fn reset(&mut self) -> Result<(), VirtioError>;

    fn negotiate(
        &mut self,
        required: u64,
        optional: u64,
    ) -> Result<u64, VirtioError>;

    fn setup_queue(
        &mut self,
        index: u16,
    ) -> Result<VirtQueue, VirtioError>;

    fn finish_init(&mut self) -> Result<(), VirtioError>;
}
```

### 验收标准

- 现有 Block、Net 回归全部符合预期。
- GPU 能完成现代 VirtIO 握手。
- 必需特性缺失时拒绝初始化。
- 队列地址、大小、索引错误时明确失败。
- 无驱动资源泄漏。

---

## G2：VirtIO-GPU 协议实现

**预计工作量：5～7 人日**

### 核心文件

```text
kernel/src/driver/virtio/gpu/protocol.rs
kernel/src/driver/virtio/gpu/device.rs
kernel/src/driver/virtio/gpu/control.rs
```

### 需要实现的命令

| 命令 | 编号 | 用途 |
|---|---|---|
| GET_DISPLAY_INFO | `0x0100` | 获取显示信息 |
| RESOURCE_CREATE_2D | `0x0101` | 创建二维资源 |
| RESOURCE_UNREF | `0x0102` | 释放资源 |
| SET_SCANOUT | `0x0103` | 设置显示输出 |
| RESOURCE_FLUSH | `0x0104` | 通知显示更新 |
| TRANSFER_TO_HOST_2D | `0x0105` | 上传像素数据 |
| RESOURCE_ATTACH_BACKING | `0x0106` | 绑定内存 |
| RESOURCE_DETACH_BACKING | `0x0107` | 解绑内存 |
| GET_CAPSET_INFO | `0x0108` | 查询加速能力 |
| GET_CAPSET | `0x0109` | 读取能力集合 |
| GET_EDID | `0x010A` | 获取显示器信息 |
| UPDATE_CURSOR | `0x0300` | 更新光标 |
| MOVE_CURSOR | `0x0301` | 移动光标 |

### 命令头设计

```rust
#[repr(C)]
struct GpuCtrlHeader {
    command_type: u32,
    flags: u32,
    fence_id: u64,
    ctx_id: u32,
    ring_idx: u8,
    padding: [u8; 3],
}

const _: () = assert!(
    core::mem::size_of::<GpuCtrlHeader>() == 24
);
```

实际 DMA 传输采用显式小端编码，避免直接转换 Rust 结构体内存。

### 编码任务

- [ ] 实现命令编码器及响应解析器。
- [ ] 实现响应长度验证。
- [ ] 实现 GPU 错误码映射。
- [ ] 实现 Fence ID 分配。
- [ ] 校验返回的 Fence ID 和标志。
- [ ] 实现 controlq。
- [ ] 初始化 cursorq。
- [ ] 实现 GET_DISPLAY_INFO。
- [ ] 校验最多 16 个 Scanout 的设备信息。
- [ ] 实现配置变更事件读取与确认。

### 验收标准

Aurora 能够从真实 QEMU VirtIO-GPU 设备读取显示配置。

预期日志示意：

```text
gpu: device=virtio-gpu-pci
gpu: version_1=true
gpu: controlq=ready
gpu: cursorq=ready
gpu: display_info=ok
gpu: scanout=0 enabled=true
```

这些是规划中的日志格式，尚未实现。

---

## G3：GPU 显存与资源管理

**预计工作量：7～12 人日**

这是最关键的基础阶段之一。

### 核心文件

```text
kernel/src/display/buffer.rs
kernel/src/driver/virtio/gpu/resource.rs
kernel/src/driver/virtio/gpu/transfer.rs
```

### 资源对象建议

```rust
struct GpuResource {
    id: u32,
    generation: u32,
    width: u32,
    height: u32,
    stride: u32,
    format: PixelFormat,
    backing: DmaBuffer,
    state: ResourceState,
    last_fence: u64,
}
```

### 生命周期

```text
Free
  ↓
Allocated
  ↓
Created
  ↓
BackingAttached
  ↓
Ready
  ↓
InFlight
  ↓
Ready / Displayed
  ↓
Retiring
  ↓
Released
```

设备状态不明时进入 `Quarantined`，待完成确认或复位确认后才释放 DMA。

### 显存预算

按每像素 4 字节计算。

| 分辨率 | 单缓冲 | 双缓冲 | 三缓冲 |
|---|---:|---:|---:|
| 1280×800 | 3.91 MiB | 7.81 MiB | 11.72 MiB |
| 1920×1080 | 7.91 MiB | 15.82 MiB | 23.73 MiB |
| 2560×1440 | 14.06 MiB | 28.13 MiB | 42.19 MiB |
| 3840×2160 | 31.64 MiB | 63.28 MiB | 94.92 MiB |

当前内核堆整体窗口只有 4 MiB，无法依靠常规堆承担图形缓冲分配。

同时，现有 `DriverCtx::alloc_dma()` 使用按阶页分配，长度必须按整页及二次幂页数规划。

首期建议：

```text
1280 × 800 × 4 = 4,096,000 字节
实际使用 1000 页
DMA 申请 1024 页 = 4 MiB
```

⚠️ 修订：现状比原句更危险——`DriverCtx::alloc_dma()`（`driver/mod.rs:309-315`）只校验长度是整页倍数，**不校验页数是否为 2 的幂**，直接算 `(len / PAGE).ilog2()`；请求 1000 页会得到 `ilog2(1000)=9`，即实际只映射 512 页（2 MiB），而 `DmaEntry` 记录的窗口长度仍是 4,096,000 B，会越出实际分配。接入前必须先补显式检查（或向上取整到 1024 页）并配一个「非 2 的幂页数」负样本；首期按 1024 页申请。

后续再支持多段 DMA backing，避免高分辨率下依赖大块连续物理内存。

### 验收标准

- 连续创建、释放 1000 次图形资源。
- DMA 和 MMIO 占用恢复基线。
- 非法资源 ID 被拒绝。
- 资源代次失效后无法继续使用。
- 显存不足能够返回错误。
- 未完成的 GPU 操作不会导致提前释放内存。

---

## G4：实现真正的 VirtIO-GPU 显示输出

**预计工作量：7～10 人日**

### 完整命令顺序

```text
GET_DISPLAY_INFO
       ↓
RESOURCE_CREATE_2D
       ↓
RESOURCE_ATTACH_BACKING
       ↓
CPU 填充测试图案
       ↓
TRANSFER_TO_HOST_2D
       ↓
SET_SCANOUT
       ↓
RESOURCE_FLUSH
       ↓
QMP 屏幕截图验证
```

### 首期像素格式

建议采用：

```text
VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM
```

与现有 XRGB8888 在 x86-64 小端环境下建立明确的转换关系，不能直接把 Aurora 的格式编号当成 VirtIO 格式编号。

### 测试图案

```text
┌──────────────────────────────┐
│ 红色区域       │ 绿色区域     │
│                │              │
├────────────────┼──────────────┤
│ 蓝色区域       │ 白色区域     │
│                │              │
│    帧序号 + 非对称定位标记    │
└──────────────────────────────┘
```

### 验收标准

- 独立 VirtIO-GPU 设备完成 Scanout。
- 屏幕截图颜色和坐标完全正确。
- 能够证明输出来自 GPU 资源。
- 去掉必要的像素传输时，画面判据能够发现异常。
- 设备返回错误时不死锁。
- 缺少有效输出时可安全进入备用显示或串口模式。

**G4 完成后，可以称为 VirtIO-GPU 显示驱动已实现。此时仍由 CPU 生成主要像素。**

---

## G5：统一接入 AUI 桌面与用户态显示

**预计工作量：10～15 人日**

### 修改范围

```text
kernel/src/display/frame.rs
kernel/src/display/output.rs
kernel/src/display/submit.rs
kernel/src/display/surface.rs
kernel/src/main.rs
crates/aui-compositor/src/lib.rs
```

### 建议统一输出对象

```rust
enum DisplayOutput {
    Framebuffer(FramebufferOutput),
    VirtioGpu(VirtioGpuOutput),
}
```

```rust
impl DisplayOutput {
    fn mode(&self) -> DisplayMode;

    fn present(
        &mut self,
        frame: &FrameView,
        damage: &[Rect],
    ) -> Result<PresentReceipt, DisplayError>;
}
```

### 新渲染流程

```text
Live Desktop ──┐
               ├── CPU 绘制或应用 Surface
Ring3 App ─────┘
                     ↓
               Damage Manager
                     ↓
               DisplayOutput
                /         \
       Framebuffer      VirtIO-GPU
```

### 编码任务

- [ ] 分离绘制缓冲与显示设备。
- [ ] 允许没有 Limine Framebuffer 的显示初始化路径。
- [ ] 保留现有 Framebuffer 作为备用后端。
- [ ] 将 Live 桌面接入统一输出层。
- [ ] 将 Ring 3 `SYS_DISPLAY_PRESENT` 接入统一输出层。
- [ ] 保持显示持有者和句柄权限检查。
- [ ] 保持整批矩形预检行为。
- [ ] 将逐像素读取优化为按行或按段搬运。
- [ ] 将鼠标坐标范围绑定到当前显示模式。
- [ ] 同步处理桌面分辨率变化。

特别需要处理当前 `stage_mouse()` 先于显示设备初始化、并且依赖 Limine 帧缓冲尺寸的问题（已核对 `kernel/src/main.rs:411-419`：`stage_mouse()` 在 `stage_framebuffer()` 之前执行，并直接取 `limine::framebuffer()` 的宽高）。

### 验收标准

- 自研 AUI 桌面可在 VirtIO-GPU 上启动。
- 计算器正常显示。
- 文件管理器正常显示。
- 设置、任务监视器、窗口拖动正常。
- 鼠标边界与实际分辨率一致。
- GPU 初始化失败时仍可进入可用的备用界面。

---

## G6：2D 性能优化

**预计工作量：10～15 人日**

### 主要优化方向

#### ① 精确脏矩形

当前按脏行输出时，鼠标移动可能导致整行像素复制。

假设分辨率为 1920×1080，鼠标变化面积为 32×32。

| 更新方式 | 每次像素数据量 |
|---|---:|
| 全屏更新 | 8,294,400 B |
| 更新 32 个完整行 | 245,760 B |
| 精确更新 32×32 矩形 | 4,096 B |

精确矩形传输理论上能够显著减少更新字节数，实际帧率提升仍需测量。

#### ② 脏矩形合并

```text
相邻矩形 → 合并
重叠矩形 → 合并
矩形过多 → 转为较大区域
覆盖率过高 → 全帧更新
```

#### ③ 硬件光标

使用 VirtIO-GPU 的 cursorq。

- 64×64 光标资源。
- `UPDATE_CURSOR` 上传和设置光标。
- `MOVE_CURSOR` 更新位置。
- 切换硬件光标时关闭软件光标绘制。
- 出现异常时切换回软件光标。

#### ④ 双缓冲与异步提交

**进展（2026-12-31）**　`gpu-async` 在同步首帧后交替使用扫描资源 3 和 1，资源 2 留给光标。
设备忙时，CPU 在画布上继续绘制并合并损伤。最后一条 FLUSH 回执通过后才能复用旧槽。
当前实现采用两个扫描资源，第三缓冲仍为可选方案。验证范围见 A.11～A.14。

```text
CPU 绘制 Frame N+1
         │
         ├── GPU 处理 Frame N
         │
         └── 显示 Frame N-1
```

增加：

- Front Buffer
- Back Buffer
- 可选第三缓冲
- Fence 管理
- 提交队列
- 背压与丢帧策略
- 缓冲年龄及历史脏区补偿

不能把 Fence 完成直接等同于显示器垂直同步完成。VirtIO-GPU 的命令完成和物理显示时序需要分别测量。

### 性能验收目标

| 场景 | 建议目标 |
|---|---|
| 桌面静止 | 无变化时零像素上传。周期刷新间的实测结果见 A.7 |
| 鼠标移动 | 硬件光标模式无需重传桌面。KVM 与 TCG 的实测区间见 A.6 |
| 窗口拖动 | 无残影、无丢失区域。默认文件窗口三步拖动的 KVM 与 TCG 结果见 A.8 |
| 1920×1080 桌面 | 在指定加速环境下争取 60 FPS |
| 局部提交 | 更新范围外像素保持不变。设备刷新范围与允许变化区域的区别见 A.8 |
| 连续显示 | 目标为 10,000 帧无资源泄漏。A.10～A.12 和 A.14 覆盖同步更新、异步探针和完整桌面。客户机指定计数稳定，A.12 与 A.14 分列宿主内存变化，仍需更长时间观测 |

---

# 八、真正的 GPU 硬件渲染加速

G0～G6 完成之后，重点进入 GPU 执行绘制命令的阶段。

## G7：GPU 3D Context 与 VirGL

**预计工作量：20～35 人日**

### 技术架构

```text
Aurora GPU Runtime
         ↓
VirGL Command Stream
         ↓
VirtIO-GPU 3D Driver
         ↓
QEMU
         ↓
virglrenderer
         ↓
Host OpenGL Driver
         ↓
物理 GPU
```

该架构允许 Aurora 借助宿主机的图形驱动完成实际渲染工作。

### 命令实现

| 命令 | 用途 |
|---|---|
| CTX_CREATE | 创建渲染上下文 |
| CTX_DESTROY | 释放上下文 |
| CTX_ATTACH_RESOURCE | 绑定资源 |
| CTX_DETACH_RESOURCE | 解除绑定 |
| RESOURCE_CREATE_3D | 创建三维资源 |
| TRANSFER_TO_HOST_3D | 上传纹理和数据 |
| TRANSFER_FROM_HOST_3D | 读取渲染结果 |
| SUBMIT_3D | 提交绘制命令 |

### 编码任务

- [x] 用宿主 qtest 协商特性、查询两组能力，分别用 Windows 和 WSL 的 Rust 重放核对控制队列（A.15）。
- [x] 由 Aurora 在 GL 设备上协商 `VIRTIO_GPU_F_VIRGL`，保留原 2D 路径（A.16 独立测试）。
- [x] 由 Aurora 查询 VirGL、VirGL2 Capset，并与宿主录制对照（A.16）。
- [x] 锁定兼容的 VirGL 协议与渲染器版本（A.17，Windows 1.3.0-1 与上游 1.3.0 头文件）。
- [ ] 实现 GPU Context。
- [ ] 实现纹理、顶点与渲染目标资源。
- [ ] 实现受控 Command Buffer 提交。
- [ ] 实现 Fence 及完成通知。
- [ ] 实现上下文关闭与资源回收。
- [ ] 在用户态建立最小 VirGL 编码验证程序。
- [ ] 实现硬件绘制三角形。

### 第一个真正的 GPU 加速验收程序

```text
GPU Demo 01

1. 创建设备上下文
2. 创建顶点缓冲
3. 创建渲染目标
4. 上传三个顶点
5. 创建着色器
6. 提交绘制命令
7. 等待 Fence 完成
8. 显示彩色三角形
9. 读取渲染结果并验证
```

### 验收证据

必须同时满足：

- Aurora 正确提交 `SUBMIT_3D`。
- 宿主机 virglrenderer 确实接收到命令。
- GPU 渲染结果通过像素校验。
- 宿主机使用真实硬件渲染设备。
- 排除 llvmpipe 等软件渲染器。
- 禁用绘制命令后测试图案消失。

**这是 Aurora OS 可以开始宣称具备实际 GPU 硬件渲染能力的关键节点。**

---

## G8：AUI GPU 渲染器

**预计工作量：25～45 人日**

### 核心目标

将 AUI 中大量 CPU 绘制操作转换为 GPU 绘制命令。

### 建议新增模块

```text
crates/aui-gpu/
├── src/
│   ├── lib.rs
│   ├── renderer.rs
│   ├── command.rs
│   ├── batch.rs
│   ├── texture.rs
│   ├── atlas.rs
│   ├── pipeline.rs
│   ├── glyph.rs
│   ├── clip.rs
│   ├── transform.rs
│   ├── shadow.rs
│   └── cache.rs
```

### GPU 绘制命令模型

```rust
enum DrawCommand {
    Clear {
        color: Color,
    },
    FillRect {
        rect: Rect,
        color: Color,
    },
    RoundedRect {
        rect: Rect,
        radius: u16,
        color: Color,
    },
    DrawTexture {
        texture: TextureId,
        src: Rect,
        dst: Rect,
    },
    DrawGlyphRun {
        run: GlyphRunId,
        position: Point,
        color: Color,
    },
    PushClip {
        rect: Rect,
    },
    PopClip,
}
```

### 分阶段替换

| 阶段 | GPU 加速内容 |
|---|---|
| G8.1 | 纯色矩形、清屏 |
| G8.2 | 图片与纹理 |
| G8.3 | 透明混合与裁剪 |
| G8.4 | 圆角和渐变 |
| G8.5 | 字形纹理图集 |
| G8.6 | 阴影与模糊 |
| G8.7 | 窗口动画、缩放与变换 |
| G8.8 | 批量绘制与缓存 |

### 重要设计原则

当前 AUI 的 `PixelTarget` 可以继续承担软件后端职责。

需要在更高层增加绘制命令入口，避免把每次像素写入翻译成一次 GPU 命令。

正确的提交粒度应该是：

```text
1000 个 UI 图元
       ↓
生成 DrawCommand
       ↓
按材质、纹理、裁剪状态进行批处理
       ↓
有限批次的 GPU Draw Calls
```

需要保持透明元素的原始绘制顺序，防止优化批次时改变视觉结果。

### 验收标准

- 同一桌面支持 CPU 和 GPU 两种渲染后端。
- 两个后端使用同一份界面布局与应用逻辑。
- 软件渲染结果可作为 GPU 正确性参考。
- 矩形、纹理、文字和透明混合分别具备截图测试。
- GPU 后端无法使用时自动选择软件后端。

---

## G9：用户态 GPU 服务与窗口合成器

**预计工作量：30～50 人日**

这一步可以在 G5 后开始，与 G7、G8 并行。

### 目标架构

```text
                Desktop Shell
                      │
       ┌──────────────┼──────────────┐
       │              │              │
   文件管理器       音乐播放器       浏览器
       │              │              │
   Surface A      Surface B      Surface C
       └──────────────┼──────────────┘
                      ↓
              Window Compositor
                      ↓
                 GPU Renderer
                      ↓
               Display Service
```

### 需要设计的对象

| 对象 | 职责 |
|---|---|
| GPU Device | 设备能力与生命周期 |
| GPU Context | 独立渲染上下文 |
| GPU Buffer | GPU 可使用的内存 |
| GPU Surface | 可显示的图形内容 |
| GPU Texture | 图片和纹理 |
| GPU Fence | 异步完成状态 |
| GPU Command Buffer | 渲染命令 |
| Swapchain | 多缓冲呈现 |
| Display | 显示器与模式 |

### 建议用户态 API

```rust
device.query_caps()

device.create_context()

device.create_buffer(desc)

device.create_texture(desc)

context.submit(commands)

device.wait_fence(fence, timeout)

display.present(surface, damage)

display.set_cursor(cursor)
```

具体系统调用编号、句柄类型、权限位和 ABI 布局需要单独制定 ADR。

### 资源隔离要求

- 应用只能操作已授权的 GPU 对象。
- 应用不能直接访问 PCI BAR。
- 应用不能直接获得 DMA 物理地址。
- GPU 命令提交有长度与资源配额限制。
- 应用退出时完成上下文和资源回收。
- 合成器拥有显示输出控制权。
- 设备异常能够终止受影响的提交并进入恢复流程。

---

## G10：Mesa、OpenGL 与 Vulkan

**预计工作量：60～150 人日，取决于用户空间兼容能力。**

### 第一部分：Mesa 移植

```text
Application
    ↓
EGL / OpenGL ES
    ↓
Mesa
    ↓
Gallium VirGL
    ↓
Aurora GPU ABI
    ↓
VirtIO-GPU
```

### 移植前置条件

- 稳定的 C 运行库
- 动态链接器
- pthread 或兼容同步实现
- TLS 线程本地存储
- mmap 与共享内存
- 文件描述符和设备接口
- 线程同步与事件通知
- 可用的构建工具链
- 足够大的文件系统

建议先完成受限的 Mesa 用户态移植，支持 EGL 无窗口渲染，再对接 Aurora 原生窗口系统。

> ⚠️ 核对（2026-12-30）：上列前置中，动态链接器、TLS/`arch_prctl`、文件背 mmap 已由 ADR-893/894 落地，musl 动态 hello 已跑通（ADR-899）；但 **pthread 依赖的 futex、poll/select/epoll、POSIX 共享内存/memfd、设备 fd（DRM 风格渲染节点）以及大于 1 MiB 的可用根卷** 目前都还没有，是 G10 开始前的硬前置。

### 第二部分：OpenGL

分阶段目标：

```text
EGL 初始化
    ↓
OpenGL ES 2.0 基础绘制
    ↓
纹理与着色器
    ↓
OpenGL ES 3.x
    ↓
SDL 图形应用
    ↓
更完整的 OpenGL 支持
```

### 第三部分：Vulkan

采用 VirtIO-GPU Venus 路线。

```text
Vulkan Application
        ↓
Vulkan Loader
        ↓
Mesa Venus ICD
        ↓
Aurora GPU ABI
        ↓
VirtIO-GPU Blob / Context
        ↓
Host Vulkan Driver
```

需要进一步实现：

- `VIRTIO_GPU_F_RESOURCE_BLOB`
- `VIRTIO_GPU_F_CONTEXT_INIT`
- Host Visible Memory
- Blob Mapping
- Venus Capset
- Shared Memory
- GPU 内存映射与同步
- Vulkan WSI
- Vulkan Swapchain

### 验收程序

| 程序 | 证明能力 |
|---|---|
| EGL Initialize | 图形上下文初始化 |
| GL Triangle | OpenGL 基础绘制 |
| Textured Cube | 纹理与三维管线 |
| SDL Demo | 第三方窗口应用 |
| Vulkan Triangle | Vulkan 基础执行 |
| Vulkan Cube | Vulkan 呈现与同步 |
| 图形一致性测试集 | API 正确性与兼容性 |

---

## G11：原生物理显卡驱动

**预计工作量：以年为单位规划完整支持。**

建议首款目标选择具体型号的 Intel 集成显卡，冻结 CPU、主板、固件和显示接口组合。

### Intel 显卡开发顺序

```text
I0  PCI 识别及硬件资料确认
I1  BAR 与寄存器映射
I2  显示器探测和 EDID
I3  Display Pipe 与 Plane
I4  显示模式设置
I5  图形内存与 GTT
I6  Framebuffer Scanout
I7  硬件光标
I8  Blitter 与硬件复制
I9  Command Submission
I10 Render Engine
I11 Mesa 用户态驱动适配
I12 电源管理和恢复
```

AMD 同样需要独立处理：

- 固件装载
- 显存管理
- GPU 地址空间
- 显示控制器
- 命令队列
- 渲染与计算引擎
- 电源与复位

我建议优先实现一款具体硬件的稳定驱动，再逐渐扩展设备覆盖范围。

---

# 九、GPU 测试与验收体系

## 9.1 自动化测试矩阵

| 测试编号 | 测试内容 | 验收条件 |
|---|---|---|
| GPU-001 | PCI 识别 | ID、Class 与宿主机一致 |
| GPU-002 | Capability | BAR 和偏移有效 |
| GPU-003 | 特性协商 | 必需特性全部接受 |
| GPU-004 | Control Queue | 正确提交和回收 |
| GPU-005 | Cursor Queue | 正确更新光标 |
| GPU-006 | Display Info | 有效显示配置 |
| GPU-007 | Resource Create | 成功创建 |
| GPU-008 | DMA Backing | 正确绑定内存 |
| GPU-009 | Scanout | 正确显示测试图案 |
| GPU-010 | Dirty Rect | 仅目标区域变化 |
| GPU-011 | Fence | 完成状态与序号准确 |
| GPU-012 | 双缓冲 | 连续帧内容正确 |
| GPU-013 | 资源回收 | 无泄漏 |
| GPU-014 | 显存不足 | 有明确的失败返回 |
| GPU-015 | 超时处理 | 无无限等待 |
| GPU-016 | 设备重置 | 能恢复或安全降级 |
| GPU-017 | 桌面启动 | AUI 正常显示 |
| GPU-018 | Ring 3 输出 | 用户态应用正确提交 |
| GPU-019 | 3D Context | 创建与销毁成功 |
| GPU-020 | 硬件三角形 | 宿主 GPU 执行绘制 |
| GPU-021 | 纹理渲染 | 像素结果正确 |
| GPU-022 | 多窗口合成 | 窗口遮挡、透明正确 |
| GPU-023 | 进程退出 | 所有相关资源可回收 |
| GPU-024 | 后端切换 | GPU 与软件模式可用 |
| GPU-025 | 长期运行 | 无持续内存增长 |

## 9.2 三套独立验证手段

```text
第一套：内核内部验证
    KTests、状态机、资源计数

第二套：宿主机显示验证
    QMP、截图、像素比对、设备 Trace

第三套：物理 GPU 验证
    GPU 渲染器信息、硬件负载、执行统计
```

只有三套证据相互吻合，才能确认硬件绘制真的生效。

## 9.3 性能指标

建议新增以下真实统计项，并用于任务监视器。

```text
GPU Backend
GPU Device
Display Resolution
Frame Time P50
Frame Time P95
Frame Time P99
Rendered Frames
Presented Frames
Dropped Frames
Draw Calls
Texture Memory
Allocated Buffer Bytes
DMA Upload Bytes
Dirty Rect Count
Queue Depth
Fence Latency
GPU Reset Count
```

没有硬件接口可以读取的显存使用率、温度、频率等指标应显示为不可用。

---

# 十、整个操作系统的开发路线图

建议采用六条相互独立的开发主线。

| 主线 | 主要职责 | 优先级 |
|---|---|---|
| A：内核基座 | 内存、调度、线程、同步、稳定性 | P0 |
| B：存储系统 | AuroraFS、大文件、缓存、恢复 | P0 |
| C：图形系统 | GPU、合成器、Mesa、显示 | P0 |
| D：驱动系统 | USB、音频、网络、电源 | P0 |
| E：应用兼容 | Linux ABI、musl、工具链、SDK | P1 |
| F：系统产品 | 桌面、安装、更新、软件中心 | P1 |

## 10.1 里程碑规划

| 里程碑 | 主要目标 | 关键验收 |
|---|---|---|
| M1 内核稳定版 | 清理历史测试偏差、内存资源问题 | 完整测试矩阵稳定 |
| M2 可持久化系统 | AuroraFS 扩容、大文件、系统盘 | 安装后重启正常使用 |
| M3 图形驱动版 | VirtIO-GPU G0～G5 | GPU 驱动独立输出桌面 |
| M4 基础办公版 | USB、音频、网络、终端 | 键鼠、音视频与基本联网 |
| M5 GPU 加速版 | G6～G8 | 实际 GPU 绘制与桌面加速 |
| M6 用户态桌面版 | G9、窗口服务 | 应用隔离与桌面独立重启 |
| M7 应用兼容版 | Mesa、SDL、Linux ABI | 第三方图形应用 |
| M8 真机测试版 | Intel GPU、硬件适配 | 指定 PC 日常运行 |
| M9 开发者预览版 | SDK、软件包、文档 | 第三方开发者能够开发应用 |
| M10 正式发行候选 | 安全、更新、恢复、长期验证 | 具备正式发布证据 |

---

# 十一、GPU 工期估算

以下按熟悉 Rust 内核、VirtIO 和图形系统的工程师估算，包含基本开发与测试，不包含上下游长期等待。

| 阶段 | 工作内容 | 预计人日 |
|---|---|---:|
| G0 | 测试基线 | 3～5 |
| G1 | 通用 VirtIO Transport | 5～8 |
| G2 | GPU 协议 | 5～7 |
| G3 | 资源管理 | 7～12 |
| G4 | GPU 显示 | 7～10 |
| G5 | AUI 接入 | 10～15 |
| G6 | 2D 优化 | 10～15 |
| G7 | VirGL 3D | 20～35 |
| G8 | AUI GPU Renderer | 25～45 |
| G9 | 用户态合成器 | 30～50 |
| G10 | Mesa、OpenGL、Vulkan | 60～150 |
| G11 | 真机 GPU | 单独长期立项 |

### 阶段性工作量

| 可交付成果 | 累计工作量 |
|---|---:|
| 独立 GPU 显示驱动 | 27～42 人日 |
| GPU 输出桌面 | 37～57 人日 |
| 优化后的 2D 桌面 | 47～72 人日 |
| 实际 GPU 3D 绘制 | 67～107 人日 |
| GPU 加速 AUI | 92～152 人日 |
| 用户态图形系统 | 122～202 人日 |
| Mesa、OpenGL、Vulkan | 182～352 人日 |

这些是用于排期的初步估算。Mesa 移植、Linux 兼容层、真机驱动的不确定性较高，实际工作量可能明显增加。

> ⚠️ 补充：以上人日只计编码与测试，未计本仓库每片必做的 ADR 裁决、负样本变异证红、宿主机第二仪器对账、`check` 门禁和完整判定矩阵回归（完整矩阵单跑一次就要数小时，且常需同 ELF 单跑清偏差）。按仓库历史节奏，建议把这些估算视为下限、排期乘 1.5～2 倍。

---

# 十二、建议的多 Agent 分工

结合你当前项目的开发方式，我建议每个 Agent 负责清晰独立的模块。

| Agent | 负责范围 | 主要文件 |
|---|---|---|
| Agent 1 | VirtIO 传输层 | `driver/virtio/transport.rs`、`queue.rs` |
| Agent 2 | GPU 协议与资源 | `driver/virtio/gpu/` |
| Agent 3 | 显示输出与 Surface | `display/` |
| Agent 4 | AUI 渲染器 | `crates/aui-gpu/` |
| Agent 5 | 用户态合成器 | `user/compositor/` |
| Agent 6 | QEMU 验证工具 | `tools/gpu_*.py` |
| Agent 7 | 内核测试 | `ktests/display/` |
| Agent 8 | 性能与回归 | Benchmark、性能基线 |

主 Agent 统一管理：

- 接口定义
- ADR 裁决
- `Cargo.toml`
- `kernel/src/main.rs`
- `tools/aurora.py`
- 模块依赖关系
- 内容合并
- 最终端到端验证

> ⚠️ 补充：按仓库 `AGENTS.md`/`COORD.md`，仪器（QEMU、整链、check）同一时刻只能一个 agent 占用。多 agent 适合并行写代码/设计/评审，编译与 QEMU 验证必须串行排队，否则串口日志与镜像会互相踩。

### 并行开发依赖关系

```text
                    G0 测试基线
                         │
                         ▼
                    G1 Transport
                         │
              ┌──────────┴──────────┐
              ▼                     ▼
          G2 协议实现          显示输出层设计
              │                     │
              ▼                     │
          G3 资源管理               │
              │                     │
              └──────────┬──────────┘
                         ▼
                    G4 GPU显示
                         │
                         ▼
                    G5 桌面接入
                         │
              ┌──────────┴──────────┐
              ▼                     ▼
          G6 性能优化          G9 用户态合成器
              │                     │
              ▼                     │
          G7 VirGL                  │
              │                     │
              ▼                     │
          G8 GPU Renderer           │
              └──────────┬──────────┘
                         ▼
                    G10 Mesa
                         │
                         ▼
                    G11 真机GPU
```

---

# 十三、当前项目的实际验证情况

⚠️ 修订（2026-12-30 复核 `H:\plan\.refs` 与源码）：原表把「静态检查 56/56」写成已通过，但 `H:\plan\.refs\aurora-check-wsl.log` 实际是 **53 ok / 3 FAIL**；`aurora-check.log`（Windows 直跑）因 `cargo` 不在 PATH 直接失败。核对后判定为**副本取证缺陷而非主仓回归**：副本里 `docs/release/sbom.json` 等被 CRLF 化导致 `check-sbom-formats` 失败，`check-nofloat`/`check-nofloat-exempt` 失败是因为调用时未提供内核 ELF 路径；本次在 `H:\aurora-os`（纯 LF 主仓）单独重跑 `check_sbom_formats()` 返回 `[]`（零错误）。要在 `.refs` 留下 56/56 证据，必须在纯 LF 树且带内核 ELF 参数重跑 check。

| 验证项目 | 实际结果（2026-12-30 复核） |
|---|---|
| Git 当前提交 | ✅ `ecee4d84`（主仓 `git log -1`）；`H:\plan\aurora-os` 为同提交副本（文本文件被 CRLF 化） |
| 默认内核构建 | 原记录 ✅；`.refs` 未留存构建日志，本次未重跑 |
| 静态检查 | ⚠️ 原记录「56/56」与 `.refs` 日志不符：`aurora-check-wsl.log` 为 **53 ok + 3 FAIL**（`check-sbom-formats`、`check-nofloat`、`check-nofloat-exempt`，原因见上）；主仓 `sbom` 门禁本次单独复核返回 `[]`（零错误）。需在纯 LF 树带 ELF 重跑后才可写 56/56 |
| AUI Desktop 宿主测试 | ✅ 239/239（`.refs/desktop-test.log`：`239 passed; 0 failed`，14 条 warning） |
| AUI Compositor 宿主测试 | 源码 `#[test]` 计数 53，与计划一致；`.refs` 无对应日志，本次未单跑 |
| 默认内核注册测试 | 默认无特性档 **118/118**（BACKLOG ADR-888/890）；带特性档 119～250 条，ADR-903 默认 FAT 根回归 222/222；全仓 `ktest!(` 注册点共 344 处（含特性门控） |
| desktop-ui 镜像构建 | 原记录 ✅；`.refs` 无日志，本次未复核 |
| 桌面系统镜像 | 原记录 256 MiB；`.refs` 无日志，本次未复核 |
| QEMU 显卡 PCI 布局 | ✅ ID/Class/BAR 编号本次用 QEMU 11.1.0 QMP `info pci` 复核一致；BAR 尺寸沿用原枚举，未在本次输出中显示 |
| Aurora VirtIO-GPU 输出 | 未实现（`gpu.rs` 只有 ID/模式/探测；`probe_device` 硬依赖 BAR0，`virtio-gpu-pci` 会返回 `NoMmio`） |
| 内置 GPU 能力 | 任务监视器 GPU 数值确为 mock（`crates/aui-desktop/src/apps/monitor.rs:117`） |
| 硬件 3D 渲染 | 未验证 |
| 当前版本完整 QEMU 矩阵 | 本次未运行 |
| 真机硬件验证 | 仓库清单 `docs/hardware/bringup.md` 51 条仍全部「待测/未验证」（0/51） |

另外，三个值得关注的问题（复核更新）：

1. `088d8219` 的整链是**显式 `--accel kvm`** 跑的（不是判定表默认 TCG），130 行 119 符合 / 11 不符合；同参数 KVM 复跑 2/11 转绿、9 项复现；改回默认 TCG 复核 5/11 转绿、6 项仍红（含 `t_proc_kill` 相关 3 项 HANG、PIT latch 游标、QMP 截图锚点错位等），详见 BACKLOG §S0.4。当前 HEAD 未重跑完整矩阵。
2. `auicalc.elf`/`heapprobe.elf` 夹具重生成风险由 `check-assembly-fresh` 门禁覆盖（`.refs/aurora-check-wsl.log` 该行 ok）；跨树（Linux/Windows）字节一致性仍未单独证明。
3. WSL 环境确无 `/dev/dri`（本次复核仍如此），且 WSL 的 QEMU 是 10.2.1，而主仓 `.tools/qemu` 是 11.1.0 并带 `virtio-gpu-gl-pci`；VirGL/Venus 的真实硬件验收必须换有 GPU 的宿主机。

项目原始工作区保持干净，临时验证产物已清理。

---

# 十四、我最推荐的下一步开发顺序

如果由我来负责 Aurora OS 的整体技术路线，我会把接下来几个阶段安排为：

| 顺序 | 任务 | 目的 |
|---|---|---|
| 1 | 当前内核完整回归和稳定性治理 | 建立可靠基线 |
| 2 | AuroraFS 容量扩展 | 解决真实软件安装问题 |
| 3 | VirtIO-GPU G0～G4 | 获得自主显示输出能力 |
| 4 | VirtIO-GPU G5～G6 | 让现有桌面受益 |
| 5 | USB HID 和 HDA | 获得实际键鼠与音频能力 |
| 6 | TTY、Futex、Poll、线程支持 | 支撑复杂应用 |
| 7 | VirGL 与 AUI GPU Renderer | 实现真正的 GPU 加速 |
| 8 | 用户态桌面与窗口服务 | 提升系统可靠性 |
| 9 | Mesa、SDL、Linux 兼容层 | 扩展应用生态 |
| 10 | 指定 Intel 硬件真机适配 | 进入实际电脑环境 |

---

## 参考技术资料

本次分析还参考了此前获取的官方规范和上游源码快照。当前联网检索服务不可用，未重新在线核验最新版本。

- [OASIS VirtIO GPU 设备规范](https://github.com/oasis-tcs/virtio-spec/blob/master/device-types/gpu/description.tex)
- [VirtIO PCI Transport 规范](https://github.com/oasis-tcs/virtio-spec/blob/master/transport-pci.tex)
- [QEMU VirtIO-GPU 官方文档](https://www.qemu.org/docs/master/system/devices/virtio/virtio-gpu.html)
- [QEMU VirtIO GPU 2D 实现](https://github.com/qemu/qemu/blob/master/hw/display/virtio-gpu.c)
- [QEMU VirtIO GPU VirGL 实现](https://github.com/qemu/qemu/blob/master/hw/display/virtio-gpu-virgl.c)
- [Linux VirtIO GPU 协议定义](https://github.com/torvalds/linux/blob/master/include/uapi/linux/virtio_gpu.h)
- [Mesa Venus 官方文档](https://docs.mesa3d.org/drivers/venus.html)

---

**最终建议：Aurora OS 非常值得继续做自主内核和自主桌面。GPU 方面，优先采用 VirtIO-GPU → VirGL → Mesa → 原生显卡驱动的演进路线。**

第一阶段将 **G0～G6** 单独作为一个完整项目立项，实现自主显示驱动、AUI 桌面接入、硬件光标和精确局部更新。

第二阶段将 **G7～G10** 作为真正的图形加速项目，完成 GPU 渲染、窗口合成以及 OpenGL、Vulkan 应用支持。

这样既能保留你当前已经积累的大量内核和 AUI 成果，又能让 Aurora OS 逐步具备现代通用桌面操作系统的核心能力。

---

# 附录 A：计划核对与修订记录（2026-12-30）

## A.1 总体结论

**方向可行。** 计划对仓库现状的把握总体准确：主要瓶颈（1 MiB AuroraFS 卷、64 KiB 单文件写缓存、内核态桌面、无图形服务/同步原语/大文件容量）、GPU 驱动现状（只有识别与探测）、VirtIO-GPU 2D → VirGL → Mesa → 原生驱动的路线都与 `H:\plan\aurora-os`（`ecee4d84`）和 `H:\plan\.refs` 对得上。G0～G4（2D 显示输出）可以作为第一阶段直接立项；G5～G6 可行但要动 `frame.rs`/`main.rs` 与 ABI 边界；G7 起受宿主 GPU 与用户态前置条件约束，**当前 WSL 环境无法完成 G7 的硬件证据**（无 `/dev/dri`、QEMU 10.2.1）。

**原稿需要改的地方**（均已就地修订）：

1. §13「静态检查 56/56」与 `.refs` 日志矛盾（日志为 53 ok + 3 FAIL，根因是副本 CRLF 化与缺 ELF 参数）；主仓 sbom 门禁已单独复跑通过。
2. §5.2 对 `handshake()` 的描述偏轻：它写入 `driver_feature = 0` 且只写 word 0，任何特性（包括 `VIRTIO_F_VERSION_1`）都没有协商。
3. G3 的 `alloc_dma` 风险不是「ilog2 向下取整」一句带过即可：它还**不校验页数是否为 2 的幂**，1000 页会被静默截成 512 页却仍记录 4,096,000 B 窗口。
4. §5.3 需明确旧设计文档的 20 字节 `hdr` 是错的，正确为 24 字节（含 `ring_idx`）。
5. §13「默认内核注册测试 118 条」应限定为无特性默认档；带特性档为 119～250 条（ADR-903 默认 FAT 根回归 222/222），全仓注册点 344 处。
6. §2.1 musl 尺寸 823,472 B 是 ADR-899 记录值，主仓当前 `build/s5-dyn/libc.so` 为 823,456 B（16 B 差，未归因），接入时以实际产物为准。
7. G0/G7 需写明宿主前提：WSL 的 QEMU 10.2.1、无 `/dev/dri`，VirGL 硬件验收须换真 GPU 宿主；并先验证 `-display none` 下 QMP `screendump` 对 virtio-gpu scanout 是否有效。
8. G10 前置条件里应把 futex、poll/epoll、共享内存/memfd、设备 fd、>1 MiB 根卷标成「当前缺失」。
9. §11 工期未计仓库强制的 ADR/负样本/第二仪器/整链成本；§12 多 agent 必须遵守仪器串行（`COORD.md`）。
10. §5.1 BAR 尺寸未能用本次 `info pci` 输出复核（只复核了 ID/Class/BAR 编号）；§5.1 原「QEMU 11.1.0 枚举数据」与本次复核一致。

## A.2 逐项核对表

| 计划结论 | 证据位置 | 判定 |
|---|---|---|
| `ecee4d84` 为当前 main | `git -C H:\aurora-os log -1` | ✅ |
| `H:\plan\aurora-os` 是该提交副本 | 逐文件比对，差异为文本 CRLF 化（含 README/sbom/`aurora.py` 等） | ✅（副本取证注意 LF） |
| AuroraFS 2048 块 × 512 B = 1 MiB | `crates/aurorafs-mkfs/src/lib.rs:24-28` | ✅ |
| 单文件写缓存 64 KiB | `kernel/src/filesystem/aurorafs_writebuf.rs` `MAX_CACHED_FILE_BYTES = 65536` | ✅ |
| 安装入口 64 KiB | `kernel/src/sched/store_abi.rs` `STORE_PKG_MAX = 65536` / ADR-900 `store_install` 长度 1..=65536 | ✅ |
| BusyBox 451,312 B | `kernel/fixtures/busybox.elf` | ✅ |
| 动态 musl libc 823,472 B | ADR-899 记录 823,472 B；主仓当前 build 产物 823,456 B | ⚠️ 以产物为准 |
| 1 MiB 卷放不下 libc + BusyBox | 823,472 + 451,312 = 1,274,784 > 1,048,576；ADR-899 记录 BusyBox 跳过 | ✅ |
| 当前无 futex/poll/PTY/termios syscall | `kernel/src/sched/user.rs` `SYS_*` 清单 | ✅ |
| HDA 仅探测、xHCI 仅基础 | `driver/hda.rs`、`driver/xhci.rs` | ✅ |
| 桌面运行在内核中 | `kernel/src/main.rs:4307` `desktop_ui_loop()` | ✅ |
| GPU 代码仅为识别/模式/探测 | `kernel/src/display/gpu.rs`；`probe_device` 依赖 BAR0 | ✅ |
| `MMIO_SLOTS/DMA_SLOTS` 16、`LARGE_MAX` 2048 | `driver/mod.rs:37,42,49` | ✅ |
| 堆窗口 4 MiB | `memory/heap.rs:30` | ✅ |
| Surface 20 / 1280×800 / 1000 页 | `display/surface.rs:28,32,36` | ✅ |
| `SYS_DISPLAY_PRESENT = 95` 两条显示路径 | `sched/user.rs:443`、`main.rs:4307`、`display/submit.rs` | ✅ |
| QMP 截图已有 `qmp_screendump`/`ppm_read` | `tools/aurora.py:19830,19936` | ✅ |
| QEMU 显卡 PCI ID/Class/BAR 编号 | 本次 QEMU 11.1.0 QMP `info pci` 三种设备复核 | ✅（BAR 尺寸未复核） |
| `handshake()` 只处理有限特性 | `driver/virtio.rs:620-690` 写 `driver_feature=0` 且仅 word 0 | ⚠️ 实为不接受任何特性 |
| 旧设计的 20 字节 hdr 过期、eventq 不应加 | 旧设计文档 §3.1；`.refs/virtio_gpu.h` 24 字节结构；标准两队列 | ✅ |
| 命令编号表 0x0100～0x010A、0x0300/0x0301 | `.refs/virtio_gpu.h` 枚举 | ✅ |
| `alloc_dma` ilog2 向下取整 | `driver/mod.rs:309-315` 无 2 的幂检查；1000 页→512 页 | ✅（需补检查） |
| `stage_mouse()` 先于显示初始化且依赖 Limine FB | `main.rs:411-419`、`main.rs:516-525` | ✅ |
| 任务监视器 GPU 数据为 mock | `crates/aui-desktop/src/apps/monitor.rs:117` | ✅ |
| 真机清单 51 条全未测 | `docs/hardware/bringup.md` 51 行均待测/未验证 | ✅ |
| 静态检查 56/56 | `.refs/aurora-check-wsl.log` 53 ok + 3 FAIL；主仓 `check_sbom_formats()` 本次返回 `[]`（零错误） | ⚠️ 原结论不成立，需重跑取证 |
| AUI Desktop 239/239 | `.refs/desktop-test.log` `239 passed; 0 failed` | ✅ |
| AUI Compositor 53/53 | 源码 `#[test]` 计数 53；无日志 | ☑️ 计数一致，未单跑 |
| 默认内核 118 条测试 | 默认无特性档 118/118（BACKLOG ADR-888/890）；全仓 344 注册点 | ✅（需限定档位） |
| 088d8219 KVM 119/130 | BACKLOG §S0.4（44288-44299）：显式 `--accel kvm`，119 符合/11 不符；TCG 复核 6 项仍红 | ✅（需注明 KVM 与 TCG 差异） |
| 硬件 3D 渲染未验证 | 无 virgl/venus 实现；WSL 无 `/dev/dri` | ✅ |
| 完整矩阵本次未运行 | `.refs` 无矩阵日志；BACKLOG 最近记录亦未重跑完整矩阵 | ✅ |

## A.3 未验证/证据缺口（不得写成已通过）

- 默认内核构建成功、desktop-ui 镜像构建成功、256 MiB 桌面镜像：`.refs` 未留存日志，本次未重跑。
- AUI Compositor 53/53 未在本次单跑（仅源码计数一致）。
- 静态检查 56/56 需在纯 LF 树带内核 ELF 重跑后才能留证。
- QEMU 显卡 BAR 尺寸、QMP 截图在 `-display none` + virtio-gpu 下的行为未测。
- 真实 GPU 上的 VirGL/Venus 渲染未验证（当前 WSL 无 `/dev/dri`）。
- 物理真机 51 项仍全部待测。
- `build/s5-dyn/libc.so` 823,456 B 与 ADR-899 记录 823,472 B 的 16 B 差异未归因。

## A.4 建议的开工顺序（修订版）

1. **先补 G0 的三个取证前提**：① `alloc_dma` 页数 2 的幂检查 + 负样本（G3 之前必须先做，否则显存分配会静默截断）；② 验证 QEMU `-display none` 下 virtio-gpu scanout 的 QMP `screendump`；③ 在纯 LF 树带 ELF 重跑 `check` 留 56/56 证据。
2. 然后按原计划 G0 → G1 → G2 → G3 → G4 推进；G1 的第一个验收必须是 64 位特性协商 + `VIRTIO_F_VERSION_1` 缺失拒绝。
3. G7 的宿主能力检查可先按 A.15 执行。实际绘制验收还要识别渲染器和物理设备，排除 llvmpipe 等软件路径。
4. G10 之前补齐 futex/poll/共享内存/设备 fd 与根卷容量；这些是 Mesa/Venus 的硬前置，不要等移植到一半才发现。

## A.5 G6 硬件光标与显存不足回退（2026-12-30）

本次覆盖 GPU-005、GPU-014 和 GPU-024 中的光标场景。WSL、QEMU 10.2.1、KVM，
桌面内核 SHA-256 前缀 `4958e80bc93b`。命令和判据见 [ADR-910](../aurora-os/docs/adr/ADR-910-GPU桌面输出与输入取证.md)。

| 运行 | 条件 | 实测结果 |
|---|---|---|
| run-002 | virtio-vga，显式 `--gpu-cursor-oom` | 一次 OutOfMemory，一次隐藏。首次输入前中心有软件指针，两角移动、拖窗和应用切换通过，DESKTOP-OK |
| run-003 | virtio-vga，同样的 4,100,000 字节上限，普通判据 | QEMU 退出 0，工具退出 1，CONTENT-MISMATCH，负样本符合预期 |
| run-004 | virtio-vga，正常显存 | 扫描图中心无重复箭头，硬件光标 29 次 MOVE，DESKTOP-OK |
| run-005 / 006 | std-vga / virtio-gpu-pci，正常显存 | 分别验证帧缓冲软件指针与 VirtIO 硬件指针，均 DESKTOP-OK |

故障档仍由 VirtIO 扫描输出桌面，只有指针切换到软件绘制。
本次未验证运行中队列故障、异步提交、10,000 帧资源稳定性或真机加速。

## A.6 G6 纯鼠标移动零桌面重传（2026-12-30）

**KVM 两种 VirtIO 设备均通过。TCG 的 virtio-vga 在后续复测中也取得了零重传记录。**
在默认桌面空白区按 y=24、x=640→736→832→736→640
往返共 384 像素。核对四个 PS/2 包、四个 MOVE 和下一拍的结束标记 (608,24)。
完整计数区间内不允许传输和刷新，包括最后一步 MOVE 之后的提交。
复跑见 [ADR-910](../aurora-os/docs/adr/ADR-910-GPU桌面输出与输入取证.md) 的 `--gpu-cursor-motion`。

| 运行 | 设备与条件 | 传输 / 刷新 | 结果 |
|---|---|---|---|
| run-011 | KVM，virtio-vga，隔离副本在最后一步强制补画 | 1 / 1 | CONTENT-MISMATCH，检测到 124×37 的多余刷新 |
| run-012 | KVM，virtio-vga，恢复正常内核 | 0 / 0 | DESKTOP-OK |
| run-013 | KVM，virtio-gpu-pci | 0 / 0 | DESKTOP-OK |
| run-016 | TCG，virtio-vga | 12 / 12 | CONTENT-MISMATCH，四组任务栏和小组件刷新，未取得零重传证据 |

上表正常内核为 `4958e80bc93b`。run-014 显存不足、run-015 KVM 和 run-017 TCG 普通交互均通过。

后续桌面 ELF `633ad7e06204` 的 `motion/`（KVM）和 `tcg-motion/`（TCG）均使用 virtio-vga，
四次移动至结束标记之间均为 0 XFER、0 FLUSH，归档根目录见 A.8。
两次测量都没有跨过下一轮周期刷新，不能据此排除 run-016 的情况，也不能把差异归因于拖窗修复。

## A.7 G6 静止区间零上传与跨秒刷新流量（2026-12-30）

**四次测量共 12 个静止区间，均为零上传、零刷新，持续 569.010～1,976.860 ms。**
默认 1280×800 桌面在无输入时仍会按访客运行时间跨秒刷新，每次提交 494,528 B 的矩形逻辑载荷。
指针停在 (640,24)，取一轮完整刷新校准后，连续观察三轮。每段从上轮最后一次 FLUSH 到本轮第一次
XFER，期间无键鼠或光标活动。QEMU 10.2.1 的 UTC 微秒时间与宿主单调时钟交叉检查。
复跑命令和取证阈值见 [ADR-910](../aurora-os/docs/adr/ADR-910-GPU桌面输出与输入取证.md) 的 `--gpu-idle`。

| 独立副本运行 | 三段零上传时长（ms） | 三个完整周期总时长（s） | 平均逻辑载荷（B/s） |
|---|---|---:|---:|
| run-002 · KVM virtio-vga | 923.664、926.972、983.072 | 2.844919 | 521,485.50 |
| run-003 · KVM virtio-gpu-pci | 1,209.032、569.010、956.864 | 2.745028 | 540,462.25 |
| run-005 · KVM virtio-vga 还原复测 | 976.437、934.714、1,199.057 | 3.124207 | 474,867.38 |
| run-009 · TCG virtio-vga | 1,976.860、1,861.025、1,918.134 | 5.774238 | 256,931.56 |

每周期恰好三对资源 1 的传输和刷新。按每像素 4 B 折算，平均速率取 1,483,584 B 除以
三周期实测总时长，包含刷新耗时。分区与合计各自四舍五入。

| 区域 | 左上角与尺寸 | 像素/周期 | B/周期 | run-002 B/s | run-003 B/s | run-005 B/s | run-009 B/s |
|---|---|---:|---:|---:|---:|---:|---:|
| 任务栏（含时钟） | (0,764) 1280×36 | 46,080 | 184,320 | 194,367.57 | 201,440.57 | 176,992.11 | 95,763.29 |
| 日期与天气 | (1000,16) 262×128 | 33,536 | 134,144 | 141,456.40 | 146,603.97 | 128,810.93 | 69,694.39 |
| 系统 | (1000,154) 262×168 | 44,016 | 176,064 | 185,661.52 | 192,417.71 | 169,064.34 | 91,473.89 |
| 合计 | 全屏的 12.07% | 123,632 | 494,528 | 521,485.50 | 540,462.25 | 474,867.38 | 256,931.56 |

时钟原始脏区 84×36，经玻璃面板扩绘后覆盖整条任务栏。速率衡量矩形逻辑载荷，无法据此推算物理总线流量。
四次正向均为桌面 ELF `81d28701fcc0`，后续交互和退出均通过。TCG 纯移动的独立测量见 A.6。

本机证据目录为 `aurora-os/build/gpu-verify/idle-81d28701fcc0/`。运行号仅在该目录内有效。

- **独立复算**　从 `run-NNN-trace.log` 重取停车后的连续事件，核对 `run-NNN-window.txt` 和
  `run-NNN.json` 的 `idle`。12 段 UTC 时长、周期、计数及速率全部一致，与清单中单调时钟读数最大相差 5.907 ms。
- **负样本**　run-004 在校准后 263.181 ms 多传一次 16×16@(400,16)，首轮矩形不符，
  `idle-extra.log` 记录 `CONTENT-MISMATCH`。还原后 run-005 通过，见 `idle-restored.log`。
- **回归**　默认内核 run-010 为 118/118、PASS(33)，见 `run-010-verdict.txt`。
  更新合成器和宿主测试计数后，静态检查从 54/56 恢复到 56/56，见 `idle-check-before.log` 与 `idle-check.log`。

**后续复验单独计数。** 桌面 ELF `a5f96ec4f573` 在 KVM 的两款显卡上又测得六段静止区间，
均为 0 XFER、0 FLUSH。以下路径相对 `aurora-os/build/gpu-verify/idle-recheck-a5f96ec4f573/`。

| 设备 | 原始记录 | 三段零上传时长（ms） | 三周期总时长（s） | 平均逻辑载荷（B/s） |
|---|---|---|---:|---:|
| virtio-vga | `run-004-trace.log`、`run-004.json` | 1,009.097、1,037.884、931.739 | 2.989079 | 496,334.82 |
| virtio-gpu-pci | `final/run-005-trace.log`、`final/run-005.json` | 1,006.373、1,063.361、920.343 | 3.000171 | 494,499.81 |

两跑的内核摘要一致，第二跑包含并行更新的宿主截图工具。默认内核 `8d0871805c7b` 通过 118/118，
见 `run-003-verdict.txt`。最终宿主 GPU 测试 65/65、静态检查 56/56，见 `final/final-host.log` 和
`final/final-check.log`。复验的两个 run 号与原归档重号，查阅时须先确认目录。

A.8 的同版桌面在 KVM virtio-vga 上另测三段静止区间，分别为 999.542、1,076.502、909.846 ms，
均无传输或刷新。三个完整周期的平均逻辑载荷为 495,106.28 B/s，见 `tick-Jl4VhDtJ/idle/`。

## A.8 G6 拖窗残影与区外像素（2026-12-30）

**同一桌面 ELF `633ad7e06204` 在 KVM、TCG 与两款 VirtIO 显卡的四种组合下均通过。**
独立复算 12 帧，区内 8,910,384 个像素与全量重绘一致，区外 3,377,616 个像素与前帧一致。
1280×800 默认文件窗口的窗顶从 y=70 移到 22、6、22。第一步刷新整屏，后两步各刷新 1160×652@(102,0)。
按窗口新旧位置、阴影和首步玻璃 Dock 算出损伤区，独立于设备刷新矩形。

| 检查 | 首步 | 上移 16 px | 移回 16 px |
|---|---:|---:|---:|
| 区内与同位置全量重绘不同的像素 | 0 / 798,412 | 0 / 714,592 | 0 / 714,592 |
| 区外与前一帧不同的像素 | 0 / 225,588 | 0 / 309,408 | 0 / 309,408 |

**本次取证。** 以下目录均在 `aurora-os/build/gpu-verify/tick-Jl4VhDtJ/` 下，各取本目录的 run-001。

| 加速方式 | virtio-vga | virtio-gpu-pci | 三步拖窗 |
|---|---|---|---|
| KVM | `vga-final/` | `pci-final/` | 两组均 DESKTOP-OK |
| TCG | `tcg-final/` | `tcg-pci-bPwjYPnQ/` | 两组均 DESKTOP-OK |

四组汇总见 `drag-2x2-633ad7e06204/audit.txt`。根目录的 `audit.txt` 包含诊断构建，单独留作对照。

**跨秒时为何会刷整屏。** 旧版在窗口移动时还会重画未变化的任务栏时钟。诊断版复现第二步失败时，
窗口与小组件合计 756,320 像素，玻璃任务栏再扩绘 10 行就达到 769,120，超过 768,000 的整屏阈值。
当前仅在窗口实际移动且时分不变时省去这次时钟重绘。小组件仍按秒更新，跨分钟仍重画时钟。
本次四组均保留原有的矩形与逐像素判据。

**历史对照。** `aurora-os/build/gpu-verify/drag-2QmBX4TP/` 的 run-011、012、015 为 KVM 正样本。
该目录的 TCG run-010 第二步提交了整屏，在像素比较前失败。
其下 `cli/drag-rc.On0tBqlB/status.tsv` 单独记录了真实截图复测。拖前像素写回 (500,600)
和区外 (500,652) 单比特翻转均精确报出坐标，工具退出 1。移除注入后退出 0。
复跑命令与设备事件见 [ADR-910](../aurora-os/docs/adr/ADR-910-GPU桌面输出与输入取证.md)。

**验证范围。** 同步并行改动后，`final/check-final.log` 记录静态检查 56/56，
`final/run-001.log` 记录默认内核 `725e3a50580a` 通过 118/118，退出 33。
当前 `aurora.py test` 的 133 项包括帧缓冲截图和键盘检查，未运行 `--gpu-drag`、`--gpu-cursor-motion` 或 `--gpu-idle`。
核对时两份并行矩阵尚未输出最终判定表，本次未重复启动。G6 异步提交、10,000 帧资源稳定性和真机表现仍待验证。

## A.9 G6 桌面悬停对齐与拖窗复验（2026-12-31）

**文件管理器、设置侧栏和启动器的图文已按可见像素居中，点击范围保持原样。**
[查看 1280×800 宿主渲染的前后对比图](aui-review/hover-alignment.png)。以下坐标相对各自的点击矩形，上下端点按左闭右开记录。

| 检查位置 | 调整前 | 调整后 |
|---|---|---|
| 文件侧栏「文档」 | 文字占 `9..23`，比底色中线高 1 px | 文字占 `10..24`，底色仍为 `3..31` |
| 文件操作「新建」 | 图标偏下 1 px，文字偏上 1 px | 图标和文字都以 34 px 高的按钮中线为准 |
| 设置侧栏「显示与外观」 | 组内行的底色占 `3..30` | 和组末行一样占 `3..31`，分隔线保留 |
| 启动器 | 「文件」和「任务监视器」图文中心分别偏下 7 px 和 5 px | 18 项的图文均占 `8..60`，底色占 `3..65`，上下各留 5 px |

`aui-desktop` 在绘制时测量文字首末非透明行。启动器按 36 px 图标的实际首行消除画布留白，图标阴影不计入内容高度。
测试逐行比较悬停前后的像素，检查图文是否完整落在背景内。侧栏和按钮允许奇数高度引起的半像素差。
从「下载」「显示与外观」「设置」原点击区的左下角点击，分别打开原目录、设置页和应用。

**复验。** 将两个侧栏的文字各向上挪 1 px，同时缩窄启动器底色，三项均失败，恢复后 3/3 通过。
桌面库 273/273，界面基准图比对 1/1，静态检查 56/56，默认 KVM 内核 118/118。
KVM virtio-vga 桌面 `e2e828e73919` 重跑 A.8 的三步拖窗，区内 2,227,596 个像素与全量重绘一致，
区外 844,404 个像素与前帧一致。宿主截图与 QEMU 拖窗分别取证，见 `aurora-os/build/aui-align/kfCOm4xb/`。

**当时未通过的两项。** Windows 桌面 GPU 用例 45/45，全部 GPU 用例 71/73。压力模式下的 fence 计数检查未拒绝普通两帧记录，
且 `gpu_scanout.check_stress_trace` 缺失。两项后续复验见 A.10。此次未重跑完整系统矩阵和真机测试。

## A.10 G6 连续 10,000 次局部更新与资源回收（2026-12-31）

**KVM 的 virtio-vga 与 virtio-gpu-pci 各通过 10,000 次同步更新。** 两轮使用同一内核
`e7ae8106fd33`。首帧绑定一个 1280×800 扫描资源，再交替画 16×16 紫块和清黑 32×32 方块。
每次更新后，MMIO 与 DMA 占用槽数、VirtIO 在账页框数和虚拟地址保留项数均与首帧基线相同。
退役并关闭设备后，四项回到打开前的值。之前 1,000 轮小资源创建与回收单独计数。

| KVM 档位 | 内核用例 | 首末 fence | 固件事件 | 资源 1 的传输与刷新 | 首末截图 |
|---|---:|---:|---:|---:|---|
| virtio-vga | 119/119 | 4,006 → 24,006 | 0 | 10,001 对 | 逐像素一致 |
| virtio-gpu-pci | 119/119 | 4,006 → 24,006 | 563 | 10,001 对 | 逐像素一致 |
| 切回普通 virtio-vga | 119/119 | 4,006 → 4,008 | 未采集 | 未采集 | 逐像素一致 |

每对事件含一次传输和一次刷新。首对覆盖整屏，余下 10,000 对逐次核对顺序和刷新矩形。
两张截图分别与各自的预期图比对。中间更新没有逐帧截图，fence 只表明设备命令完成。

**负样本与调度测试分列。** 下列路径相对 `aurora-os/build/gpu-verify/stress-g8WIljIS/`。
原始记录与复验分别位于根目录和 `final/`，运行号只在所在目录内有效。

| 试验 | 实际结果 |
|---|---|
| `negative/run-001` 横坐标循环缩短 | 第 33 次更新首先偏离，x 应为 1017，实收 1001。全段有 4,696 处偏差。内核 119/119，宿主报 CONTENT-MISMATCH。 |
| `negative/run-002` 资源计数负样本 | 内核报 InvalidResource，关闭成功。另有 `t_wake_preempt` 失败，合计 117/119。 |
| `negative/run-004` 同一 ELF `814b990c346b` 复跑 | 仍在首次局部更新后拦截，仅 `t_gpu_scanout` 失败，118/119。调度测试通过。首次调度失败原因未定。 |
| `negative/run-003、005` 恢复构建 `9150b32b92a4` | 两轮均为 119/119，退出 33。 |
| `final/truncated/run-001、002` 宿主记录尾部追加半条传输事件，再还原 | 两次内核均为 119/119。宿主首次指出第 20,003 行，命令退出 1。同一 ELF 还原后退出 0。 |

**复核。** 宿主原先会跳过无法解析的行，新加的四个坏样本全部复现漏检。修正后 Windows 与 WSL 的 GPU 测试均为 76/76。
隔离副本对照 Git 核实三份 SBOM 只有行尾差异，使用仓库 LF 内容后静态检查由 55/56 到 56/56。
默认 KVM 内核 `9fd730bacaae` 控制台记录 118/118、PASS(33)。运行方法和复算入口见
[ADR-910](../aurora-os/docs/adr/ADR-910-GPU桌面输出与输入取证.md)。

**本轮范围。** 追加单资源 TCG 压力验证时 WSL 文件系统只读，未取得该档和并行系统矩阵的最终判定。
下节的双缓冲探针使用独立入口，两项记录分开统计。

## A.11 G6 双缓冲换帧、同步回退与离线重放（2026-12-31）

**桌面可正常交互时，仍须核实设备是否真的换帧。** 旧判据在显存受限时曾把零次换帧记作
`DESKTOP-OK`。现行普通档要求看到资源 3 挂接、首轮整屏刷新、至少三次交替换帧和局部刷新。
只有显式指定 `--gpu-spare-oom` 的测试才按备用资源创建失败后的同步输出验收。

### 怎样重放 17 轮历史记录

在 `H:\plan` 打开 PowerShell。前两条 Python 命令任选其一，第三条单独复核压力探针。
均需保留本机 `aurora-os/build/gpu-verify/flip-dzzQlQdX/` 下的原始证据。

```powershell
$env:PYTHONUTF8 = '1'
$env:PYTHONIOENCODING = 'utf-8'
# 严格核对当前工作区
python -B doc/gpu-review/audit_desktop.py
# 使用采集时留存的源码
python -B doc/gpu-review/audit_desktop.py --archived-source
# 独立的双缓冲压力探针，G7 更改驱动后指定 G6 快照
python -B doc/gpu-review/audit_lab.py --source aurora-os/build/gpu-verify/flip-dzzQlQdX/review-OBzZrKjt/source
```

| 模式 | 本次复核结果 |
|---|---|
| 默认 | 先对照原清单核对工作区。首处差异为 `Desktop audit failed: source mismatch: tools/aurora.py`，退出 1，尚未重放。另行逐项比对还发现 `tools/test_gpu_desktop.py` 已变更。两处均涉及启动 ELF 留档。 |
| `--archived-source` | 核对固定快照 `review-OBzZrKjt/source/`，`flip.sha256` 20/20、`replay.sha256` 2/2。17 轮、126 张截图的复核输出与 [desktop.txt](gpu-review/desktop.txt) 逐行一致，退出 0。 |

17 轮中有 13 条原始 `DESKTOP-OK` 和 4 条预期的 `CONTENT-MISMATCH`。前者包含一次旧判据漏检，
后者包括两次未声明的显存限制和两次错 fence。重放成功表示能复现这些判定。当前版另行启动 QEMU 取证。

### 新旧桌面对照

下表均为 KVM、virtio-vga、1280×800。各格记录**换帧次数 / 刷新矩形数**，两项都从同步启动阶段之后计数。
同一行内使用同一 ELF。不同目录的运行号独立。

| 证据目录与 ELF 前缀 | 正常 | 显式限额 | 未声明限额 | 撤掉限额 |
|---|---:|---:|---:|---:|
| 旧判据 `first/` · `d194ed304fe6` | 32 / 54 | — | 0 / 49，误报成功 | — |
| 补查设备事件后 `final/` · `d194ed304fe6` | 33 / 55 | 0 / 46 | 0 / 50，拒绝 | — |
| 历史复验 `review-OBzZrKjt/desktop.8bWYjRC9/` · `d7af92fe63db` | 34 / 62 | 0 / 55 | 0 / 45，拒绝 | 36 / 67 |
| 当前版 `desktop-RdwmMNYR/desktop/` · `80ee213bc899` | 35 / 58 | 0 / 48 | 0 / 56，拒绝 | 34 / 57 |

前三行相对上述历史归档，末行相对 `aurora-os/build/gpu-verify/`。当前版 4 轮各有 8 张 QMP 截图，
启动摘要与镜像记录一致。两种限额均为 4,200,000 字节。未声明限额时，第 35 行本应挂接资源 3，
实际已向资源 1 传输。QEMU 退出 0，宿主判为 `CONTENT-MISMATCH`，CLI 退出 1。其余三轮 CLI 退出 0。
换帧次数随运行变化，不用作帧率指标。两款显卡的 KVM、TCG 对照与复跑方法见
[ADR-911](../aurora-os/docs/adr/ADR-911-G6桌面双缓冲异步提交.md)。

### 万次换帧的验证范围

独立探针 `424c323b3b8b` 在 KVM、TCG 各跑 virtio-vga 和 virtio-gpu-pci。四组均完成 10,000 次换帧，
每组刷新 19,999 个矩形。在途槽拒绝重用，忙时重复写入保留最后的值，复用旧槽时补上前一帧的损伤。
每次完成后检查两个像素和四项资源计数，设备复位后计数回到打开前。只有第 0、1、10,000 帧做了
全屏逐像素对账，详见 [lab.txt](gpu-review/lab.txt)。

完整桌面的占用和帧间隔见 A.12。物理垂直同步与真机表现仍待验证。

## A.12 G6 完整桌面连续换帧与长帧记录（2026-12-31）

**两组各完成 10,000 次实测换帧。** 在同一台宿主并行运行两台 KVM 客户机，使用同一份带采样的
`gpu-async` 内核 `5eb504abb8f7`，分辨率 1280×800。通过 QMP 在文件窗口的「文档」和「下载」
两行间往返移动指针。以第 200 次完成为基准，统计第 201～10,200 次完成及对应间隔。
两组各有 9,995 次悬停行切换。各 6 张悬停截图核对文件窗口内容和高亮，随后各 8 张截图复核常规桌面交互。
两组均为 `DESKTOP-OK`，QEMU 退出 0。完整读数见 [soak.json](gpu-review/soak.json)。

### 宿主 RSS 后半程还在增长吗

每 100 次完成读取一次 QEMU 的 `smaps_rollup`，含基准共 101 个采样点。以下均为 KiB。

| 显卡 | 第 200 帧 | 期间最高 | 第 5,200 帧 | 第 10,200 帧 | 相对预热结束 | 最后一次变化 |
|---|---:|---:|---:|---:|---:|---|
| virtio-vga | 310,456 | 310,496 | 309,368 | 309,392 | −1,064 | 第 5,800 帧 +24 |
| virtio-gpu-pci | 309,820 | 309,864 | 308,724 | 308,748 | −1,072 | 第 6,000 帧 +24 |

VGA 前段的 40 KiB 增量没有延续。两组 RSS 后半程均只上升一次，随后每个采样点都持平。
其他指标有不同变化。VGA 与 PCI 的私有内存较基准分别增加 136、424 KiB，最后变化在第 6,100、6,000 帧。
PSS 分别增加 2,225、2,357 KiB，末次仍有波动。采样无法排除点间峰值或未统计的泄漏。

客户机每次在最后一条 FLUSH 回执通过后采样。两组空闲页分别恒为 81,421、80,422。
两组堆活跃字节、活跃块、窗口用量、分配失败和中断拒绝数均为零，堆窗口映射 65,536 字节。
MMIO 槽、DMA 槽、VirtIO 在账页和 VA 保留项始终为 3、7、2,076、17。
每组扫描资源 1 和 3 各使用 5,000 次，分别刷新 25,002 和 24,936 个局部矩形，实测段无整屏刷新。
两组退出前串口均记录 10,240 次完成，设备各有 10,241 批命令。多出的一批没有客户机完成记录，不计入实测。

### 长间隔内的磁盘活动

间隔取相邻两次客户机完成时刻之差，包含采样、串口输出和截图停顿。下表时间单位为毫秒。
按串口顺序将相邻完成记录之间的 AHCI 取证行归入该间隔。百分位采用最近秩。

| 显卡与分组 | 间隔数 | 中位数 | P95 | P99 | 最长 |
|---|---:|---:|---:|---:|---:|
| VGA 全部 | 10,000 | 50.208 | 640.824 | 746.685 | 3,560.183 |
| VGA 无记录 | 8,715 | 49.813 | 57.105 | 62.892 | 148.612 |
| VGA 仅读 | 1,026 | 612.579 | 874.852 | 1,307.993 | 2,446.466 |
| VGA 含写 | 259 | 687.833 | 881.804 | 3,128.533 | 3,560.183 |
| PCI 全部 | 10,000 | 50.045 | 635.952 | 743.478 | 3,434.232 |
| PCI 无记录 | 8,730 | 49.636 | 57.495 | 63.766 | 146.657 |
| PCI 仅读 | 1,014 | 606.915 | 884.393 | 1,221.177 | 2,676.670 |
| PCI 含写 | 256 | 680.754 | 1,029.699 | 2,362.758 | 3,434.232 |

VGA 和 PCI 各有 1,285、1,270 个间隔超过 500 毫秒，全部出现 AHCI 记录，合计占各自实测时长的
66.07% 和 65.55%。有记录的最短间隔为 568.289、560.748 毫秒。500 毫秒仅用于描述这批分布。
最长间隔分别结束于第 2,612 和 1,268 帧，均有 126 条读和 2 条写。大多数长间隔只有读取。

| 单个间隔内的 AHCI 记录 | VGA 间隔数 | PCI 间隔数 |
|---|---:|---:|
| 60 读 | 1,025 | 1,013 |
| 66 读、2 写 | 256 | 254 |
| 120 读 | 1 | 1 |
| 126 读、2 写 | 3 | 2 |

两组实测分别记录 79,412 和 78,428 条单扇区命令。端口 5 只读，常见的 57 条读由相同的 19 个扇区地址序列重复三次组成。
端口 4 在实测段分别出现 518 和 512 条写。宿主解析各自退出后的 FAT32 卷，确认写地址与
`/w/HISTORY.DAT` 所在的第 80 扇区一致，最终扇区的 FNV-1a 与各自最后一条写记录相符。
该分布与桌面每秒采集性能、服务和启动快照，以及每五秒尝试保存历史的路径一致。
这些记录没有独立的 I/O 起止时间，无法分离磁盘、串口、客户机处理和宿主调度各自的耗时。

实测时长分别为 1,301.076 和 1,282.041 秒，平均每秒完成 7.686 和 7.800 次换帧。
该负载没有验证 1920×1080 下的 60 FPS 目标。复核方法与对照试验见
[ADR-911](../aurora-os/docs/adr/ADR-911-G6桌面双缓冲异步提交.md)。
独立旧版系统矩阵最终为 122/133 符合，退出 1，不能并入本轮专项。

重复根卷读取与 AHCI 串口输出的分组对照见 A.13。原长测沿用这一节的窗口和判据，单独重放。

## A.13 G6 根卷读取与 AHCI 串口输出对照（2026-12-31）

**优先验证同一秒内复用成功的根卷探测。** 保留逐条串口时，复用使 VGA 和 PCI 的 P95 分别下降
52.94% 和 52.46%。关闭常规逐条输出后，再复用仍分别下降 50.67% 和 51.20%。
两项同时启用时 P95 最低，但各卡仍有间隔超过 1 秒。工作区内核和正式日志保持原样。

四组各用一个独立插桩版本，每组两张卡并行运行一次。KVM、1280×800、每次 1,220 个已回执的悬停移动，
统一取第 200 次完成后至第 1,200 次完成的 1,000 个间隔。截图停顿、跨秒长帧均计入，百分位用最近秩。
下表时间单位为毫秒，末列为实测窗口内的快照次数和成功保存历史的次数。

| 设置 | 显卡 | 中位数 | P95 | P99 | 最长 | 超过 500 毫秒 | 快照 / 保存 |
|---|---|---:|---:|---:|---:|---:|---:|
| 基线 | VGA | 50.607 | 632.798 | 758.708 | 3,358.758 | 131 | 134 / 26 |
| 基线 | PCI | 50.832 | 631.078 | 831.745 | 4,160.907 | 135 | 137 / 26 |
| 仅复用 | VGA | 51.333 | 297.767 | 392.036 | 1,515.403 | 5 | 77 / 15 |
| 仅复用 | PCI | 51.056 | 300.007 | 394.987 | 2,048.187 | 6 | 77 / 15 |
| 仅减串口 | VGA | 51.869 | 465.795 | 534.403 | 1,223.698 | 23 | 95 / 19 |
| 仅减串口 | PCI | 51.589 | 459.540 | 533.604 | 1,271.732 | 23 | 95 / 19 |
| 两项同时启用 | VGA | 51.563 | 229.758 | 308.621 | 1,660.360 | 4 | 70 / 14 |
| 两项同时启用 | PCI | 51.425 | 224.268 | 284.481 | 2,874.303 | 2 | 69 / 14 |

复用组在一次定时更新内把性能快照已取得的根卷成功状态传给服务和启动快照，正常时口 5 从 57 读减到 19 读。
口 4 每次仍读 3 个扇区，保存另加 6 读、2 写。仅减串口时保留读取、校验和计数。
只看发生一次快照且未保存的间隔，VGA / PCI 中位数由基线 607.402 / 611.296 降到
仅复用的 298.862 / 304.159、仅减串口的 461.663 / 451.353、两项同时启用的 233.563 / 227.843。
同帧数下耗时越短，遇到的定时更新也越少。复用本身还减少日志行数，两项的降幅不能相加或直接换算成磁盘耗时。

八次回放共核对 8,000 个间隔、7,987 次悬停切换和 112 张截图。每次实测两槽各换帧 500 次，整屏刷新为零。
35,290 条实测 DMA 请求中，20,304 条有完整串口行，逐条核对端口、扇区和方向。
另 14,986 条处于静默区，按设备顺序和逐帧探针计数核对。148 次保存对应 296 条写，均落在口 4 第 80 扇区，
各卷末次写入的散列与退出后磁盘一致。原长测另核对 20,000 个间隔与 28 张截图，结果与 A.12 一致。
详见[四组实测数据](gpu-review/contrast.json)和[复核步骤与证据边界](../aurora-os/docs/adr/ADR-911-G6桌面双缓冲异步提交.md#根卷读取和串口输出对照2026-12-31)。

初始化、失败重试、跨拍失效与恢复，以及保留完整串口和历史双写的两卡长测见 A.14。

## A.14 G6 根卷复用的故障试验与万帧长测（2026-12-31）

**复用组的长帧减少，但服务和启动快照可能漏报当拍故障。** 保留逐条 AHCI 输出和历史双写后，
每卡 10,000 个间隔中仅 1 个超过 500 毫秒。故障试验中，性能探测成功后追加的读已失败，
当拍服务和启动快照的根卷位仍为 1。复用只在隔离副本中验证，工作区内核保持三处独立探测。

### 哪些故障能在当拍看到

两卡使用同一故障试验内核 `3cf44a078ee8`。注入器在底层实际读完首个扇区后向调用者返回
`DeviceError`。三位数字从左到右表示性能快照、服务位图、启动位图的根卷状态。
下表是两卡各自的结果，拍号按更新次序编号，初始化后首次定时更新出现在第 3 秒。

| 拍号 | 试验条件 | 根卷状态 | 口 5 读数 |
|---:|---|:---:|---:|
| 0 | 初始化，三处独立探测 | `111` | 57 |
| 1 | 定时更新，复用性能探测的成功结果 | `111` | 19 |
| 2 | 性能探测失败，服务、启动各自重试成功 | `011` | 39 |
| 3 | 性能和服务失败，启动重试成功 | `001` | 21 |
| 4 | 性能失败，服务重试成功，启动重试失败 | `010` | 21 |
| 5 | 性能成功，随后独立探针失败，服务和启动未再读根卷 | `111` | 20 |
| 6 | 三处都注入失败，均重新探测 | `000` | 3 |
| 7 | 撤销注入，重新取得成功结果 | `111` | 19 |

每卡拍内共 199 次根卷读、24 次可写卷读。连同拍间的 56 条请求，串口与 QEMU 的 279 条
块 DMA 记录逐条相符。每卡恢复后再核对 8 张桌面截图。第 5 拍的第 20 次读来自独立探针。
第 6 拍证明上拍成功值没有跨拍沿用。两次取样间发生又消失的故障仍可能漏报，持续故障也可能
等到下次更新才可见，不能承诺一秒内必报。

### 保留全部串口输出后的换帧表现

两卡使用无故障注入的 `gpu-async` 内核 `e7d9acff2c9d`，在 KVM、1280×800 下各完成 10,220 次
有回执的悬停移动。沿用 A.12 的窗口，以第 200 次完成为起点，统计到第 10,200 次完成，每个间隔均切换了悬停行。
按相邻客户机完成时刻计算间隔，保留截图停顿，百分位取最近秩。表内间隔单位为毫秒。

| 显卡 | 中位数 | P95 | P99 | 最长 | 超过 500 毫秒 | 实测秒数 | 每秒完成数 |
|---|---:|---:|---:|---:|---:|---:|---:|
| virtio-vga | 50.013 | 281.147 | 352.866 | 556.067 | 1 | 670.000 | 14.925 |
| virtio-gpu-pci | 50.061 | 281.861 | 352.862 | 538.482 | 1 | 671.183 | 14.899 |

相对 A.12 的 640.824 / 635.952 毫秒，P95 分别低 56.13% / 55.68%，中位数仍约 50 毫秒。
最长间隔分别结束于第 5,482 / 5,471 帧，均有 28 读、2 写。两次长测的内核、插桩和输入总步数不同，
每卡每版仅一轮。该比较描述实测差异，单项改动的对照见 A.13。

| 显卡 | 定时更新 | 保存 | 口 5 读 | 口 4 读 | 口 4 写 | DMA 与串口逐条相符 |
|---|---:|---:|---:|---:|---:|---:|
| virtio-vga | 670 | 134 | 12,730 | 2,814 | 268 | 15,812 |
| virtio-gpu-pci | 671 | 134 | 12,749 | 2,817 | 268 | 15,834 |

- **实测窗口**内共核对 31,646 条请求，无省略行。每次定时更新读根卷 19 次、可写卷 3 次。保存另加
  6 读、2 写。268 次保存的 536 条写都落在口 4 第 80 扇区。
- **从首次换帧完成到退出**，计入预热和后续交互后，每卡共保存 138 次、写入 276 次。
  逐次比对初建文件后的首次读、其后 275 次对前一写的读回，以及退出后 FAT32 卷中
  `/w/HISTORY.DAT` 所在扇区与末写的散列。两份文件在最后一次保存时各有 689 个样本。
- **显示与资源**方面，每卡两个扫描资源各用 5,000 次，局部刷新 22,680 / 22,684 个矩形，整屏刷新为零。
  每卡核对 6 张悬停图和 8 张交互图。客户机空闲页各保持 81,430 / 80,418，MMIO 槽、DMA 槽、
  VirtIO 在账页、VA 保留项均保持 3、7、2,076、17。每卡宿主 RSS 采样 101 次，首尾增加 40 / 44 KiB，
  最后变化在第 6,200 / 7,300 帧。采样不能排除点间峰值或更长时间的增长。

### 怎样复核

在 `aurora-os/` 执行，保留本机 `build/gpu-verify/` 下的归档。评审套件还会用到早期对照、冒烟和
故障样本。完整重放要传入 `reuse-mNsTScAf` 根目录，单传 `live/` 会略过故障试验和两组源码的关联核对。
下列命令使用本机已安装的 Rust 工具链。A.14 留档时为 115 项评审、107 项工具测试，均无跳过。A.15 新增 6 项评审。

**Windows（PowerShell 7）** 将标准输出按 LF 拼回，再与 [reuse.json](gpu-review/reuse.json) 比较。

```powershell
$env:PYTHONUTF8 = '1'
$env:PYTHONIOENCODING = 'utf-8'
$env:Path = "$HOME\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin;$env:Path"
rustc --version
if ($LASTEXITCODE) { throw 'rustc' }
$r = '../doc/gpu-review'
$a = 'build/gpu-verify/reuse-mNsTScAf'
foreach ($suite in @($r, 'tools')) {
    python -B -m unittest discover -s $suite
    if ($LASTEXITCODE) { throw $suite }
}
$lines = python -B "$r/audit_reuse.py" $a
if ($LASTEXITCODE) { throw 'audit_reuse' }
$want = Get-Content -Raw -Encoding utf8 "$r/reuse.json"
if ((($lines -join "`n") + "`n") -cne $want) { throw 'reuse.json' }
```

**WSL Ubuntu / Bash** 从 `/mnt/h/plan/aurora-os` 运行。一次评审进程出现段错误，原因未定。
仅对子进程调整栈大小并启用故障跟踪后，连续两轮通过。

```bash
(
set -eo pipefail
export PYTHONUTF8=1 PYTHONIOENCODING=utf-8 PATH="$HOME/.cargo/bin:$PATH"
ulimit -s 65536
rustc --version
r=../doc/gpu-review
a=build/gpu-verify/reuse-mNsTScAf
python3 -B -X faulthandler -m unittest discover -s "$r"
python3 -B -X faulthandler -m unittest discover -s tools
python3 -B -X faulthandler "$r/audit_reuse.py" "$a" | cmp - "$r/reuse.json"
)
```

两端各通过 **115/115** 和 **107/107**，工具测试中含 83 项 GPU 用例。两端完整重放共用同一份
[结果文件](gpu-review/reuse.json)，WSL 输出逐字节一致，Windows 仅有换行符差异。两端另行重放
[A.12 基线](gpu-review/soak.json)也相符。四次正式运行均为 `DESKTOP-OK`，QEMU 退出 0，
共核对 44 张截图。四张盘共 12 个文件的独立读回命令、原始归档清单与失败记录见
[ADR-911](../aurora-os/docs/adr/ADR-911-G6桌面双缓冲异步提交.md#根卷复用的独立复核2026-12-31)。

**下一步**　先按 [ADR-839](../aurora-os/docs/adr/ADR-839-任务监视器性能快照与网络计数.md) 和
[ADR-840](../aurora-os/docs/adr/ADR-840-任务监视器服务启动注册表与30天历史落盘.md) 明确两页能否共用同一取样时点。
若要求各自调用时的探测结果，应保留独立读取。若允许共享，先补测同拍短暂故障和跨拍持续故障的页面显示，
再考虑接入正式内核。本轮为离线复核，未重新采集 KVM、运行本版全系统矩阵或验证真实介质故障、
掉电持久性、物理刷新时序、真机及 1920×1080 下的 60 FPS。

## A.15 G7 宿主 VirGL 能力采集与跨平台重放（2026-12-31）

**通过范围**　Windows 的 QEMU 能在控制队列上返回 VirGL 和 VirGL2 两组能力。Aurora 的 Rust 代码在两端重放了同一份录制。
每次采集都使用无盘虚拟机，配置为 q35、TCG、128 MiB、`-S`。采集前后 QMP 均报告 `prelaunch`，客户 CPU 未运行。
[探针](gpu-review/virgl_probe.py)通过 qtest 操作虚拟设备。当时内核的
[`handshake`](../aurora-os/kernel/src/driver/virtio/transport.rs) 仍只选择 `VERSION_1`。

| 宿主与 QEMU | 设备和显示后端 | 设备提供的特性 | 选中的特性 | 能力组数 |
|---|---|---|---|---:|
| Windows / QEMU 11.1.0 | `virtio-gpu-pci` / `none` | `0000010130000002` | `0000000100000000` | 0 |
| Windows / QEMU 11.1.0 | `virtio-gpu-gl-pci` / `egl-headless` | `0000010130000013` | `0000000100000001` | 2 |
| WSL / QEMU 10.2.1 | `virtio-gpu-pci` / `none` | `0000010130000002` | `0000000100000000` | 0 |

三组设备均为 `00:01.0`、`1af4:1050`。PCI ID 本身无法区分 2D 与 GL。探针检查特性回读、设备状态、队列完成项、回执和复位，
还要收到带原 ID 的 `quit` 空对象应答且 QEMU 退出 0。GL 的四条请求均为 32 字节，按下表顺序提交。

| 能力 | 索引 | ID / 最高版本 | INFO / GET 的 fence | 两次响应长度（含 24 字节头） | 数据长度 | 数据 SHA-256 前 12 位 |
|---|---:|---|---|---|---:|---|
| VirGL | 0 | 1 / 1 | 1 / 2 | 40、332 | 308 | `4945ca55b3b2` |
| VirGL2 | 1 | 2 / 2 | 3 / 4 | 40、1,432 | 1,408 | `b0bcc6176d84` |

- 原两轮和修复退出消息后复采的两轮 Windows [请求与响应](gpu-review/virgl-wire.txt)均为 3,997 字节，
  [摘要](gpu-review/virgl.json)均为 986 字节。两种文件分别逐字节一致。
  两轮 [WSL 2D 对照](gpu-review/virgl-wsl-2d.json)均为 326 字节，逐字节一致，与 Windows 对照只差 QEMU 版本。
- [Rust 重放](gpu-review/virgl_replay.rs)直接编译 Aurora 的 `transport.rs`、`gpu/control.rs`、`gpu/protocol.rs`。
  两端各 **20/20**，其中 18 项为模块测试，2 项为本次重放和变异。后者拒绝 17 种异常，覆盖特性、顺序、请求、填充、上下文、
  能力 ID、全零数据、四种截短和四种旧 fence。两组数据长度是本次录制的预期值，不能当成所有 GPU 的固定上限。
- [Python 复核](gpu-review/test_virgl_probe.py)独立重算两组数据的 SHA-256。分别翻转两组数据首字节的最低位，
  或逐一改错 WSL 能力数、选中特性和复位结果，五个副本均被拒绝，还原后通过。两端各通过评审 **121/121**、工具 **107/107**。

### 两次断开的区别

**Windows 查询异常，原因未定。** 前次诊断中，QEMU `v11.1.0-12130-ge470268ff4` 的 2D、GL 设备都已报告
`realized=true`。对 `virtio-backend` 发出 `x-query-virtio-status` 后，两次均收到 `ConnectionResetError(10054)`，
QEMU 退出 3，标准错误为 `qapi-visit-core.c:52:visit_start_struct: assertion failed: (!(v->type & VISITOR_OUTPUT) || *obj)`。
本次保留原输出，未重试该查询。正式采集用 `query-status`、`query-pci` 与 qtest 设备读写，以上两次异常未计入成功轮次。

**WSL 退出回执丢失，已修复探针。** 2D 复位和第二次状态查询均已通过，读取 `quit` 应答时报
`[Errno 104] Connection reset by peer`。保持默认 TCP 设置时，末尾带 LF 的三次均失败，只移除该 LF 的三次均通过。
启用 `nodelay=on` 时两种写法各通过三次。探针沿用
[`gpu_desktop._confirm`](../aurora-os/tools/gpu_desktop.py) 的做法，仅让 `quit` 以 `}` 结束。
普通命令仍带 LF。仅收到 `SHUTDOWN` 事件、断连、错 ID 或错误应答都判失败。

### 复核方法

在 `aurora-os/` 下执行。采集目录每次新建。Windows 使用主仓的独立 QEMU，WSL 使用本机 Linux 版。
Rust 重放和六项专项测试可离线执行，不依赖 QEMU。保留 `VIRGL_WIRE` 指向本次要检查的文件。

**Windows / PowerShell 7**

```powershell
$env:PYTHONUTF8 = '1'
$env:PYTHONIOENCODING = 'utf-8'
$env:Path = "$HOME\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin;$env:Path"
$env:AURORA_QEMU = 'H:/aurora-os/.tools/qemu/qemu-system-x86_64.exe'
$r = '../doc/gpu-review'
$out = "build/gpu-verify/virgl-g7/win-$([guid]::NewGuid().ToString('N'))"
python -B "$r/virgl_probe.py" --output $out
if ($LASTEXITCODE) { throw 'capture' }
foreach ($file in @('virgl-wire.txt', 'virgl.json')) {
    fc.exe /b (Convert-Path -LiteralPath "$r/$file") (Convert-Path -LiteralPath "$out/$file")
    if ($LASTEXITCODE) { throw $file }
}
$env:VIRGL_WIRE = "$out/virgl-wire.txt"
rustc --edition=2021 --test "$r/virgl_replay.rs" -o "$out/replay.exe"
if ($LASTEXITCODE) { throw 'rustc' }
& "$out/replay.exe"
if ($LASTEXITCODE) { throw 'replay' }
python -B -m unittest discover -s $r -p test_virgl_probe.py
if ($LASTEXITCODE) { throw 'probe tests' }
```

**WSL / Bash**

```bash
(
set -eu
export PYTHONUTF8=1 PYTHONIOENCODING=utf-8 PATH="$HOME/.cargo/bin:$PATH"
export AURORA_QEMU=/usr/bin/qemu-system-x86_64
r=../doc/gpu-review
mkdir -p build/gpu-verify/virgl-g7
out=$(mktemp -d build/gpu-verify/virgl-g7/wsl-XXXXXXXX)
python3 -B "$r/virgl_probe.py" --control-only --output "$out/control"
cmp "$out/control/virgl.json" "$r/virgl-wsl-2d.json"
rustc --edition=2021 --test "$r/virgl_replay.rs" -o "$out/replay"
VIRGL_WIRE="$r/virgl-wire.txt" "$out/replay"
python3 -B -m unittest discover -s "$r" -p test_virgl_probe.py
)
```

原始归档位于 `aurora-os/build/gpu-verify/virgl-g7/`。首两轮为 `win-01/`、`win-02/`，
复核目录 `verify-XLEn5M8X/` 含 `win-03/`、`win-04/`、`wsl-02/`、`wsl-03/`、`win-query-original.txt`、
`wsl-01.log`、`wsl-location.log`、`wsl-variants.log` 和两端测试日志。
上面两个命令块各另行实跑一次，均退出 0，新增文件与对应留档逐字节相同，未计入前述四轮和两轮。
从 `aurora-os/` 运行 `sha256sum -c build/gpu-verify/virgl-g7/verify-XLEn5M8X/SHA256SUMS` 可核对录制和日志，
同目录的 `source.sha256` 核对当时的源码。G7 接入后，请切换至 `build/gpu-verify/virgl-g7/kernel-ySyTS5Ge/before/aurora-os/`，运行
`sha256sum -c ../../../verify-XLEn5M8X/source.sha256`，原始 12 项仍全部匹配。

**后续进度**　独立的 Aurora 启动试验见 A.16。
本次没有运行 Aurora 内核、系统矩阵或 3D 绘制，未锁定渲染器版本、排除软件渲染器或取得真机证据。
G7 的三角形仍须满足第八节的六项验收条件。

## A.16 G7 Aurora 启动时查询 VirGL 能力与复位（2026-12-31）

在 q35、TCG、4 核、512 MiB 下用 [独立测试](../aurora-os/kernel/src/ktests/display/gpu.rs) 启动。
`gpu-virgl` 只启用控制队列，和 `framebuffer` 同开会编译失败。通用 `handshake` 和 `Transport::open` 仍只选 VERSION_1。
测试经 `DriverCtx` 读取两页特性并核对回读，读取设备配置偏移 12 的能力数，查询后复读。
[控制队列](../aurora-os/kernel/src/driver/virtio/gpu/control.rs) 按索引取元数据，再用公告的 ID、最高版本和长度发请求。
本用例限定 GL 正好两组，ID 1 和 2 各一次，共用 4,096 字节缓冲区，含 24 字节头。更大的能力或其他组数有待扩展。

| 启动环境 | 选中特性 | QEMU 观察到的控制队列完成长度，字节 | 数据与宿主录制对照 | 内核结果 |
|---|---|---|---|---|
| Windows 11.1.0，virtio-gpu-gl-pci，egl-headless | `0000000100000001` | 40、332、40、1,432 | ID 1 版本 1，308 字节；ID 2 版本 2，1,408 字节。两组完整 SHA-256 均与 [A.15](gpu-review/virgl.json) 相符 | 119/119，退出 33 |
| Windows 11.1.0，virtio-gpu-pci，none | `0000000100000000` | 无 | 0 组 | 119/119，退出 33 |
| WSL 10.2.1，virtio-gpu-pci，none | `0000000100000000` | 无 | 0 组 | 119/119，退出 33 |

表中版本号为 QEMU 版本。Windows 首轮和复跑、WSL 对照均用 ELF `cf37a784bb46` 和整盘 `c21b27c41ac6`。
每次先比 ESP 中的内核，再以磁盘快照和单独的 NVRAM 启动，退出后核对整盘 SHA-256。
故障还原后独立副本重建的 ELF `2ba34cf3b25c` 和盘 `7af7d0fea669` 另跑 Windows 两卡，结果一致。
两次构建的代码段和只读数据段有差异，原因未定，各自成对验证。七次均按 ELF 核对 119 项用例、串口序号、总计、PASS 和进程退出码。

- [启动脚本](gpu-review/virgl_boot.py) 只核对单设备虚拟机最后一次握手。状态依次为 1、3、11、15，完成项逐一匹配同一设备与队列 0，最后归零并清除特性。内核等状态读回 0 才释放 DMA 和 MMIO。MMIO 槽、DMA 槽、VirtIO 在用页、虚拟地址预留数前后均为 1、1、0、22。
- 每次 Windows GL 合并日志的第 33、66、99、120 行均有 `ctrl 0x103, error 0x1203`。前一条均为 640×480 的 SET_SCANOUT，资源 ID 为 1。四次都早于第 136 行开始的最后一次握手，原因未定。该握手后未发 SET_SCANOUT、创建上下文或提交 3D 命令。
- 独立副本将回复区缩到 24 字节，QEMU 只返回首条 40 字节元数据。内核报 `BufferTooSmall { needed: 332, actual: 24 }`，仅 `t_gpu_virgl` 失败，118/119，退出 35。设备复位，四项资源读数恢复。未注入复位本身失败。
- 原 `virtio-gpu` 改前和改后各跑一次 WSL KVM，119/119，均完成 1,000 次资源循环，双帧 fence 为 4006、4008，两帧截图分别逐字节相同。Windows 复采 qtest 两文件与 A.15 相同。两端 Rust 重放各 23/23，含 26 个变异，GPU 宿主测试各 38/38，Python 评审各 127/127，工具各 107/107。G6 历史测试固定使用原快照，仍校验两份 14 行清单和驱动变异。
- WSL 两个副本最终 `check` 各 56/56。第一份初跑 55/56，两个 SBOM 文件按 Git 内容核对后仅在副本恢复 LF。还原副本缺 Git 信息时 54/56，指定原副本的 Git 元数据和还原工作树后通过。全系统 KVM 矩阵另计。其 `fault-lock-reentrant` 在 `next t_proc_job_wait` 后 120.2 秒超时，未到注入点。改前和改后单跑均按预期退出 39，未归因。

### 复核方法

从 `aurora-os/` 运行，使用本机归档。重新构建可在独立 WSL 副本执行 `python3 -Bu tools/aurora.py image --features gpu-virgl`，将下方两个输入替换为对应的 `build/aurora.img` 和 `target/x86_64-unknown-none/debug/aurora-kernel`。

```powershell
$env:PYTHONUTF8 = '1'
$env:PYTHONIOENCODING = 'utf-8'
$env:AURORA_QEMU = 'H:/aurora-os/.tools/qemu/qemu-system-x86_64.exe'
$a = 'build/gpu-verify/virgl-g7/kernel-ySyTS5Ge'
$out = "$a/recheck-$([guid]::NewGuid().ToString('N'))"
python -B ../doc/gpu-review/virgl_boot.py --image "$a/aurora.img" --elf "$a/virgl.elf" --output $out --pair
if ($LASTEXITCODE) { throw 'VirGL boot comparison failed' }
python -B -m unittest discover -s ../doc/gpu-review -p test_virgl_boot.py
```

```bash
set -eu
export PYTHONUTF8=1 PYTHONIOENCODING=utf-8
a=build/gpu-verify/virgl-g7/kernel-ySyTS5Ge
sha256sum -c "$a/source.sha256"
sha256sum -c "$a/SHA256SUMS"
python3 -B ../doc/gpu-review/virgl_boot.py --image "$a/aurora.img" --elf "$a/virgl.elf" --output "$a/wsl-$(date +%s)" --control-only
```

归档 `verified.json` 汇总 `pair-01/`、`pair-02/`、`restore/`、`wsl-01/` 和 `refusal-gl/`。原始串口、QEMU 合并日志和判定分别为各轮的 `serial.log`、`qemu.log`、`result.json`。源码 20/20、文件 147/147。制表时仍在写入的 `matrix.log` 已随中断现场另存。

### 只读复查与系统矩阵中断记录

从 `aurora-os/` 运行以下命令可直接核对现有记录，无需启动虚拟机。归档中的旧 `verify.py` 会重写两份清单和 `verified.json`，复查时用 [audit_virgl_boot.py](gpu-review/audit_virgl_boot.py)。

```powershell
$env:PYTHONUTF8 = '1'
$env:PYTHONIOENCODING = 'utf-8'
python -B ../doc/gpu-review/audit_virgl_boot.py
if ($LASTEXITCODE) { throw 'A.16 archive mismatch' }
python -B -m unittest discover -s ../doc/gpu-review -p 'test*virgl*.py'
```

WSL 使用 `PYTHONUTF8=1 PYTHONIOENCODING=utf-8 python3 -B ../doc/gpu-review/audit_virgl_boot.py`。
脚本先核对两份归档清单自身的 SHA-256，再读原始文件。它将三张盘的 ESP 与各自 ELF、串口和设备记录逐轮核对。
故障轮要求恰有一条 40 字节完成记录，随后复位，只有 `t_gpu_virgl` 报指定的缓冲区不足。
两端均通过 147/147、20/20 和下列 82/82，评审套件 131/131、工具 107/107、Rust 重放 23/23、GPU 宿主 38/38。

原 KVM 矩阵在 WSL 的 `/var/tmp/aurora-g7.ySyTS5Ge/build/matrix/`，合并输出在 `build/gpu-verify/virgl-g7/kernel-ySyTS5Ge/matrix.log`。
核查时已无该目录的运行进程。`run-times.tsv` 只有 30 条，最后一条为 `virtio-blk`。下一次 framebuffer 启动的 `serial.log`
停在 `next t_release_host_lifetime`，未形成 `run-031.log` 或最终判定表。中断原因未定。

另存于 `build/gpu-verify/virgl-g7/matrix-cP8yHwnz/` 的 `original/` 保留上述现场。
`replay.py` 只在本次复测进程中用原 ELF 代替构建，分别在新目录装盘，调用 `aurora.do_run`，核对 ESP 和运行摘要。两次 KVM 预算均为 120 秒。

| 复测目录 | 原 ELF 与来源 | 独立结果 |
|---|---|---|
| `fault-lock-reentrant/` | `bedfa8048c13`，原 `run-009` 崩溃留档 | 24.2 秒，`t_proc_job_wait` 通过，出现 `L4 sync: 重入获取`，无锁序级联，EXCEPTION(39)。原 120.2 秒超时未复现。 |
| `framebuffer/` | `af7c0254d4eb`，原矩阵末次盘的 ESP | 47.3 秒，189/189 PASS(33)。三份 QMP 截图经图案、D2、D4、G8 检查通过。 |

两个 `run-001` 都是独立复测。原矩阵仍缺最终结果，未将复测补入原表。

**后续进度**　协议与渲染器版本核对见 A.17。

## A.17 G7 锁定 VirGL 协议头与 Windows 渲染器版本（2026-12-31）

本机 Windows QEMU 11.1.0（`v11.1.0-12130-ge470268ff4`）的 `virtio-gpu-gl-pci` 与 `egl-headless` 组合已完成版本核对。
[版本清单](../aurora-os/tools/versions.toml) 的 `[virgl]` 固定上游提交、MSYS2 包、协议头、现场模块和控制队列记录的 SHA-256。
这里的协议基线指本次选用的命令定义和结构布局。能力集的最高版本、特性检查值和软件发行号各自独立。

| 核对对象 | 固定值和依据 |
|---|---|
| 渲染器 | [MSYS2 mingw64 1.3.0-1 发布包](https://repo.msys2.org/mingw/mingw64/mingw-w64-x86_64-virglrenderer-1.3.0-1-any.pkg.tar.zst) 的 `.PKGINFO` 与包内 DLL。安装的 `libvirglrenderer-1.dll` 共 881,380 字节，与包内文件逐字节相同，摘要 `df0d6a26ca23…`。 |
| 协议头 | [上游 1.3.0 发行提交](https://gitlab.freedesktop.org/virgl/virglrenderer/-/tree/ca50e008863837e094747a69974dde3ae148aeaa/src) 的 `virgl_protocol.h`、`virgl_hw.h`。两份头文件摘要以 `094a6e2b210f`、`191ca5cea527` 开头。包内公开接口 `virglrenderer.h` 与源码相同。 |
| 打包来源 | [MSYS2 固定配方](https://github.com/msys2/MINGW-packages/blob/b7cd25ec12cb85d3ad00834d6b919d1cd8d7fedb/mingw-w64-virglrenderer/PKGBUILD) 与 [Debian 源包清单](https://deb.debian.org/debian/pool/main/v/virglrenderer/virglrenderer_1.3.0-1.dsc) 列出的源码摘要均为 `088040d130ea…`，两处实下载的源码包一致。配方补丁只涉及 Windows 线程和 DRM 兼容头。 |
| 设备与数据 | 在同一暂停的 q35 进程中查询能力、核对加载路径与文件摘要。三次均匹配 QEMU、virglrenderer、libepoxy、EGL 和 GLESv2，完整请求及回复逐字节等于 A.15 的 [virgl-wire.txt](gpu-review/virgl-wire.txt)。 |
| 布局 | [独立 C 检查](gpu-review/virgl_abi.c) 用上游头文件确认 VirGL ID 1、最高版本 1、308 B 和 VirGL2 ID 2、最高版本 2、1,408 B。后者的 `host_feature_check_version` 在偏移 556，实读 23。偏移 696 的 64 字节名称以 ANGLE 和 NVIDIA GeForce RTX 4080 SUPER 开头，结尾截断。另核对命令头字段、CLEAR、DRAW_VBO、目标格式和绑定标志。 |

### 复查方法

从 `aurora-os/` 运行。Python 3.11～3.13 需 `zstandard`，3.14 可直接读包。Windows 实测还需 `psutil`。每次使用空闲的新输出目录。

```powershell
$env:PYTHONUTF8 = '1'
$env:PYTHONIOENCODING = 'utf-8'
$env:AURORA_QEMU = 'H:/aurora-os/.tools/qemu/qemu-system-x86_64.exe'
$v = 'build/gpu-verify/virgl-g7/version-36e84d1b'
$out = "build/gpu-verify/virgl-g7/version-$([guid]::NewGuid().ToString('N'))"
python -B ../doc/gpu-review/virgl_version.py --artifacts $v --output $out --live
if ($LASTEXITCODE) { throw 'VirGL version mismatch' }
python -B -m unittest discover -s ../doc/gpu-review -p 'test*virgl*.py'
```

[核对脚本](gpu-review/virgl_version.py) 可将 `--artifacts $v` 换成 `--download`，下载发布包、源码、标签信息、配方和两个补丁到新目录的 `inputs/`。本次使用 HTTPS 分项下载和 `--artifacts`，没有安装或更新渲染器。WSL 只重放现场数据。

```bash
set -eu
export PYTHONUTF8=1 PYTHONIOENCODING=utf-8
v=build/gpu-verify/virgl-g7/version-36e84d1b
out=$(mktemp -d build/gpu-verify/virgl-g7/abi-XXXXXXXX)
python3 -B ../doc/gpu-review/virgl_version.py --artifacts "$v" --output "$out/check"
cc -std=c11 -Wall -Wextra -Werror -I"$out/check" ../doc/gpu-review/virgl_abi.c -o "$out/abi"
cmp "$out/check/caps.bin" "$v/final/caps.bin"
"$out/abi" < "$v/final/caps.bin"
```

本机归档含 `live-01/`、`live-02/`、`final/`、`wsl-01/` 和 `abi.log`。Windows 与 WSL 各通过 18 项 VirGL 测试和 134 项评审测试。
在内存中分别改动发布包、源码包、配方和两个补丁均被拒绝。C 检查分别拒绝两处版本错误、特性检查值错误、截短及尾随数据。
原 A.16 的 147、20 和 82 项清单分别保持不变。

**下一步**　在此基线上验证上下文和资源生命周期。现有协商没有选中 CONTEXT_INIT，先保持 `context_init=0`。本项没有发送 SUBMIT_3D 或验证像素，设备报告的名称不能单独证明硬件加速。原系统矩阵中断状态不变。
