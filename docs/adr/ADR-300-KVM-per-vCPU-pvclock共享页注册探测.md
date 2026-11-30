# ADR-300：S7 KVM per-vCPU pvclock 共享页注册探测

状态：**已采纳（2026-11-30，S7b 探测档）**。关联：ADR-278/283/299。本 ADR 只增加显式 `kvm-pvclock-probe` 取证档，不改变默认构建、当前时钟源或调度语义。

## 1. 注册路径

- BSP 在物理分配器就绪后注册 slot 0；每个 AP 在 `aurora_ap_main` 建表后、开中断前注册自己的 slot。
- 每 CPU 使用探测档自己的 4096 对齐静态页；integration 层用 `mm::image_phys_of` 把镜像 VA 换成物理地址，校验 4096 对齐与 KVM 32 位地址空间后交给 arch。页生命周期为整个内核。
- CPUID 确认 KVM 与 legacy/new 时钟能力后，优先写 `MSR_KVM_SYSTEM_TIME_NEW=0x4b564d01`，否则写 legacy `MSR_KVM_SYSTEM_TIME=0x12`；值仅启用 bit0。写后必须读回启用位与物理地址。
- 注册只写 KVM pvclock MSR，不写 APIC/HPET/RTC，不调用时钟源切换。

## 2. 读取与并发边界

- `PAGES[slot]` 是内核镜像内的静态 `AtomicU32` 页，物理地址由 integration 层预先发布；arch 只保存校验后的物理地址与注册状态。
- KVM 写页内容，内核只做共享 `AtomicU32` Relaxed 读；不创建裸指针、不新增 unsafe，也不把页地址暴露给其它模块。
- 读取沿用 version 双读与 `host_pvclock::read_stable_with`；任何注册/读取失败都明确计数，不返回猜测时间。

## 3. 验证

- `kvm-pvclock-probe` 在 ACPI 后显式触发 SMP bringup，并打印每个 online CPU 的注册、版本、时间、乘数、shift 与 flags。
- 真实 KVM 运行使用 WSL `/dev/kvm` 与 `-cpu host`；TCG/非 KVM 必须拒绝，不把跳过当通过。
- 负样本：破坏物理地址对齐/32 位边界检查必须红；真实 KVM 注册或稳定读失败必须使探测档非零退出。

## 4. 实现读数（2026-11-30）

- 首轮误把 `SYSTEM_TIME_NEW` 写成 `0x4b564d04`（EOI MSR），只观察到 version 变化；按 Linux 权威文档纠正为 `0x4b564d01`，legacy 为 `0x12`，仅启用 bit0。
- WSL `/dev/kvm` + QEMU `-accel kvm -cpu host -smp 4`：BSP 注册成功，四颗 vCPU `注册=4 读回=4 错误=0`，version 为偶数，multiplier=2695135100、shift=-1、flags=1；证据 `build/s7-kvm-static-restored.log`。
- 删除 4096 对齐检查使边界格 false、QEMU 退出 35；还原后四核复绿，证据 `build/s7-kvm-static-mutant.log` / `build/s7-kvm-static-restored.log`。
- TCG 档 `run-1115` 以 Unsupported 拒绝并退出 35，不把非 KVM 跳过当通过。
- 静态页方案不新增 unsafe；默认档不链接该探测路径。真实 KVM 后续仍可能受宿主/嵌套虚拟化形状影响，本轮只代表本机这一配置。
- 最终 110 行矩阵 **110/110 全部符合、零偏差**；合成 pvclock 行 `run-1347` PASS，ELF `87036e979bf3…`，证据 `build/s7-consistency-matrix.log`。
- 双轮同 TSC 快照在真实 KVM 四核得到 `样本=8 每核单调=true stable=true 跨核=true`；把跨核比较方向反转后 `run` 精确红在 `跨核=false`，还原复绿，证据 `build/s7-consistency-restored.log` / `build/s7-consistency-mutant.log`。该证据只支持本机四核配置，不构成迁移/挂起或三云结论。

## 5. 未验证边界

尚未实现或验证：时钟源选择与切换、迁移/挂起恢复、跨 vCPU 时间一致性、PV EOI/IPI、virtio 新设备、Firecracker、ACPI S5/RTC 或三云环境。MSR 注册成功不等于产品时钟源已切换。

权威参考：Linux Kernel Documentation, [KVM-specific MSRs](https://www.kernel.org/doc/html/latest/virt/kvm/x86/msr.html)。
