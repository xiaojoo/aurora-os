# ADR-299：S7 pvclock 合成原子页与内核 reader

状态：**已采纳（2026-11-30，S7 合成 reader 首片）**。关联：ADR-278/283。本 ADR 只验证共享页读取适配，不写 MSR、不注册 per-vCPU 时钟源、不切换系统时钟。

## 1. 接口与特性边界

- 新增 optional `host-pvclock` 依赖与 `pvclock-probe` 特性；未开启时内核不链接该格式层或 ktest。
- `PvclockPage` 为 4096 字节对齐的 8 个 `AtomicU32`，前 32 字节对应 KVM `pvclock_vcpu_time_info`。
- reader 用 `Relaxed` 原子读把字段偏移交给 `host_pvclock::read_stable_with`；版本双读、重试与错误形状沿用宿主实现。
- 合成页只存在于内核静态存储，不使用裸指针、不映射物理页、不执行 `wrmsr`。

## 2. 判据

`KT_PVCLOCK_SYNTHETIC` 同时验证：4096 对齐、真实量级乘数 `1_000_000_000` 的固定点换算、stable flag、奇版本拒绝与越界 shift 拒绝。判定表新增独立行，串口锚点为 `pvclock-synthetic:` 五格。

## 3. 实现读数（2026-11-30）

- `pvclock-probe` 正向 `run-896`、还原 `run-898` 均 **96/96 PASS**；五格全真。
- 把原子页读取错误地固定到 word 0，`run-897` 的稳定读与坏 shift 两格精确红，还原后复绿。
- `host-pvclock` **10/10**，Miri **10/10**：修复 KVM `>>32` 固定点换算、shift 范围与宽乘法溢出；删除 `>>32` 的变异得到 500000005000 而非 5116，精确红。六包宿主合计 **432/432**。
- CPUID 分类把 bit0/bit3 报为 legacy/new 时钟能力，bit24 单列 stable-bit，bit1 不再冒充时钟；`handles,fs-open` 的 `run-895` **176/176 PASS**，把 new 时钟错接 bit1 的 `run-894` synthetic 格精确红。
- 最终 110 行矩阵当轮 109/110，唯一既有 `fat32-probe,handles` 行失败；同 ELF `7826bf592b2c…` 单跑 `run-1015` **154/154 PASS**，按环境形状记“不归因”，清除后 **110/110 符合**。pvclock 新行 `run-1014` PASS，ELF `0cf145236488…`。

## 4. 未验证边界

尚未实现或验证：KVM MSR 共享页映射、每 vCPU 注册、PV EOI/IPI、virtio 新设备、时钟源切换、迁移/挂起单调性、跨 vCPU 一致性、Firecracker、ACPI S5/RTC 或三云环境。合成页通过不等于 KVM 实机时钟源通过。
