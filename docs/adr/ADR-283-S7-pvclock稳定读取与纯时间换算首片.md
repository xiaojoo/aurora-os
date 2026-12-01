# ADR-283：S7 pvclock 稳定读取与纯时间换算首片

状态：**已采纳（2026-11-29，S7 首片）**。关联：ADR-278 S7。本 ADR 只固定 KVM pvclock 共享页的读取/换算契约，不切换 Aurora 当前时钟源，不宣称 KVM 实机或云启动已验证。

## 1. 共享页与稳定读取

采用 KVM `pvclock_vcpu_time_info` 32 字节布局：version/pad、tsc_timestamp、system_time、tsc_to_system_mul、tsc_shift/flags。所有整数按小端、32 位原子读模型读取。

读取算法：读 version → 必须为偶数 → 读字段 → 再读 version；两代版本相同且均为偶数才接受。奇版本、版本变化或重试耗尽返回显式错误，不返回猜测时间。

## 2. 换算

`delta = now_tsc - tsc_timestamp`（模 2^64）；shift 非负左移，负 shift 右移；再用 `u128` 计算 `system_time + delta * mul`，超出 `u64` 返回溢出。乘数为零视为无效页。

flags 保留 `TSC_STABLE` 与 `GUEST_STOPPED` 位；本片不据此改变时钟选择。

## 3. 验证与边界

- 宿主测试：已知换算、正/负 shift、奇版本重试、版本变化、回绕 TSC、128 位中间结果、溢出、零乘数、monotonicity。
- 变异：去掉二次版本校验、翻转 shift 方向、退回 64 位乘法，测试必须红。
- 尚未实现 CPUID/KVM 检测接线、MSR 共享页映射、每 vCPU 时钟源切换、PV EOI/IPI、virtio 新设备、Firecracker、ACPI S5/RTC 或三云实测。

## 4. 实现读数（2026-11-29）

- `host-pvclock` **8/8**：已知换算、正/负 shift、奇版本重试、版本变化拒绝、TSC 回绕、128 位溢出、零乘数、单调性；宿主六包 **368/368**。
- 变异：去掉二次版本相等校验使 `changed_version_is_rejected` 红；翻转 shift 方向使 `positive_and_negative_shift` 红；还原后均绿。
- 尚未接内核 CPUID/MSR/时钟源，KVM 实机与三云环境未验证。

## 5. CPUID/KVM 检测报告

- `CpuFeatures` 增 hypervisor、12 字节 signature、KVM 与 kvm_clock 报告；只在 hypervisor 位有效时读 0x40000000 叶，KVM 时钟能力取 0x40000001 EAX 低两位。
- `KT_HYPERVISOR_DETECT` 在 `handles` 档验证原始 CPUID signature、分类一致性与已知 KVM 字符串，`run-393` PASS；`fault-cpuid-corrupt-signature` 在 `run-394` 精确红在 `raw=false`。
- 当前 QEMU 报告 hypervisor=true、signature=`TCGTCGTCGTCG`、kvm=false；这不构成 KVM 支持证明。MSR 共享页与时钟源切换仍未实现。

## 6. KVM ABI 勘误（2026-11-30）

- §2 的换算式遗漏 KVM 要求的 `>> 32`。正确式为 `system_time + (((delta << shift) * multiplier) >> 32)`；负 shift 先右移 delta，所有移位、乘法与加法使用 checked/u128 运算，越界返回显式错误。
- 原测试使用 multiplier=1，未覆盖该偏差；后续 KAT 必须使用 KVM 实际量级乘数，并变异删除 `>>32` 使测试红。
- `kvm_clock` 不能取 CPUID leaf `0x40000001` EAX 低两位：bit0 是 legacy clock，bit1 是 `NOP_IO_DELAY`，bit3 是 `CLOCKSOURCE2`，bit24 表示 stable-bit 解释支持。分类函数需分别报告 legacy/new/stable，bit1 单独不得报时钟。
- 本勘误只修正纯函数与检测契约；不启用 MSR、不切换时钟源、不宣称 KVM 实机或安全启动。

## 7. 勘误落地（2026-11-30）

- 换算实现为 `system_time + (((delta << shift) * multiplier) >> 32)`；shift 限定 `-63..=63`，乘法与加法溢出显式拒绝。
- 测试改用真实量级乘数 `1_000_000_000`，已知答案 5116；新增越界 shift 与宽乘法溢出，`host-pvclock` **10/10**。删除 `>>32` 的变异精确红，证据 `build/s7-pvclock-shift-mutant.log` / `build/s7-pvclock-fixed.log`。
- CPUID 已按 bit0/bit3/bit24 分列 legacy/new/stable-bit，bit1 单独不报时钟；内核合成证人 `run-895` 176/176，bit1 误分类变异 `run-894` 精确红。
