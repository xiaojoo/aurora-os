# ADR-304：S7 KVM pvclock 时钟源选择与切换

状态：**已采纳（2026-12-01，S7c）**。关联：ADR-278/283/299/300/302/305；BACKLOG §603。

## 实现与边界

本 ADR 在既有默认关闭的 `kvm-pvclock-probe` 隔离边界内增加时钟源选择、切换和单调读数，不新增 Cargo 特性、syscall、锁、`unsafe`、驱动访问或地址空间变化。选择规则只影响探测档的 Monotonic 时间，不改变 RTC WallTime；KVM pvclock 的 `system_time` 只作为运行期单调计时来源，不能解释为墙上时间，也不宣称挂起、迁移或三云环境下的时间连续性。

## 2. 决策

1. 只有以下条件全部成立才选择 `kvm-pvclock`：
   - CPUID KVM 签名有效且 KVM clocksource2 能力为真；
   - KVM stable-bit 能力为真；
   - 所有已注册 CPU 的 pvclock 页注册成功、读回成功且无错误；
   - ADR-300 的双轮 `每核单调 + stable + 跨核不倒退` 一致性为真；
   - PIT 标定可用；
   - 当前 CPU 的稳定 pvclock 读数带 `TSC_STABLE`，且其绝对 `system_ns` 不早于切换前的 PIT-TSC uptime。
2. 任一条件不满足则选择 `pit-tsc`，并记录拒绝原因；不得把“没读成功”记成“支持”。
3. 切换采用基线法，不重锚 `BOOT_TSC`：
   ```text
   baseline_ns = pvclock_system_ns - pit_tsc_uptime_us × 1000
   uptime_us  = (pvclock_system_ns_now - baseline_ns) / 1000
   ```
   这保证切换点连续，同时后续速率来自 KVM pvclock。`pvclock_system_ns_now < baseline_ns`、当前页读取失败或 stable 位丢失一律返回 `None`，不得静默回退 PIT-TSC 冒充切换成功。
4. 页读取使用当前 CPU 槽位；未注册或解码失败不回退其他 CPU。`system_time` 倒退同样返回 `None`，由判据红暴露而不是取绝对值或重算基线。
5. 不改变 `clock::micros` 的 PIT 标定语义；它是选择前的 Monotonic 源和换算器。选择后 `clock::uptime_micros` 报告 `kvm-pvclock` 口径，而 `clock::hz` 仍报告 PIT 标定结果；探测启动日志以 `clocksource: 判定 源=...` 显式区分二者。
6. 切换调用点放在既有 `stage_kvm_pvclock` 内：integration 传入当前 TSC 与切换前的 PIT-TSC uptime，`arch` 不反向依赖 `clock`；`time` 只通过 `pvclock::uptime_or_fallback(now_tsc)` 取得选择后的读数。`uptime_or_fallback` 的 `None` 表示“未选择”，`Some(None)` 表示“已选择但读取失败”，两者不混用。

## 3. 备选方案

- **启动即只使用 pvclock**：`BOOT_TSC` 在串口阶段建立，而 per-vCPU 页要等 MM、CPUID、ACPI/SMP 后才可用；强行取消锚点会让标定前时间不可判。
- **失败自动回退 PIT-TSC**：能让 uptime 看似始终可用，但会把页撕裂、CPU 未注册或 host 时间倒退伪装成正常计时，无法满足本仓库“新证人必须会咬”的纪律。
- **新增 `pvclock-clocksource` 特性**：ADR-298/303 已实测新特性名会改变 crate metadata 与链接布局，并能扰动未启用档；现有探测特性已经隔离该路径，无需再扩特性图。
- **直接采用 pvclock 绝对 `system_ns` 作 uptime**：会把宿主任意计时原点冒充 guest boot 后的 uptime，且改变 32 号 ABI 的启动锚点语义。

## 4. 影响

正面：KVM 档不再只证明“页已注册”，而证明时间读数进入产品单调时钟接口；为 Firecracker/virtio-mmio 路线提供时钟源前提。默认档与既有 117 行判定表代码路径不变。

负面与代价：探测档的 uptime 在页读取失败时变为不可用；这是有意失败关闭。切换前后的微小速率差仍取决于 KVM 时间精度，不宣称与 PIT 标定误差一致。挂起、迁移和跨重启连续性未验证。

## 5. 验收与负样本

- `host-pvclock` 增加选择、基线和倒退拒绝测试；任一必需能力、CPU 注册、一致性、标定、stable 或基线连续性条件被单独放宽时，对应测试必须红。
- 内核 `t_pvclock_synthetic` 增加无 MSR 的合成选择/连续性判据，证明界面而非真实 KVM 也能独立检查换算。
- WSL 真实 KVM 四核档必须打印：所有能力为真、四核注册和读回为 4、错误为 0、双轮一致性为真、源为 `kvm-pvclock`、切换前后 uptime 不倒退，且判定为真。
- 至少执行源码变异：忽略 KVM clocksource2、忽略跨核一致性、忽略 CPU 页读回；三者均须使真实 KVM 启动判定红。stable flag、基线倒退和缺证据回退由 `host-pvclock` 与内核合成判据逐项证红。
- 默认和探测两档构建、两档 ktests、六包宿主测试、nightly Miri strict provenance、`check 25/25`、完整 117 行矩阵均须通过；真实 KVM 证据单独留档，不把 TCG 失败冒充通过。

## 6. 实现读数（2026-12-01）

- `host-pvclock` 增 `ClockSource`、`ClocksourceEvidence`、`select_clocksource`、`clocksource_baseline_ns`、`uptime_us_since_baseline`；十项证据单独缺一即回退，共 **13/13**。六包宿主 **437/437**，WSL nightly Miri strict provenance **13/13**。
- 内核 `t_pvclock_synthetic` 从四格扩为七格：源选择、十项缺证据回退、基线连续、倒退拒绝均纳入判定。`pvclock-probe` 档 `run-2718` PASS，`run-2719` 起判定行七个证据格全真。
- WSL `/dev/kvm` 四核 `kvm-pvclock-probe`：最终 ELF `5a16e7c45e6a…` 的 `run-3459/run-3460` 均得到 `注册=4 读回=4 错误=0 一致性=true`、`cpuid kvm/new/stable=true`、切换基线连续和最终判定 true；宿主独立 `clocksource_kvm_witness` 两次返回空。两跑整体退出 35 来自本片前已存在、ADR-299/300 证据同样可查的 `t_copy_user` ring3 结算缺陷，不把该缺陷记成时钟源通过。
- 三类真实 KVM 源码变异：忽略 clocksource2 `run-3461`、忽略跨核一致性 `run-3462`、忽略四核页读回 `run-3463`，均无法产生 `clocksource` 切换/判定行；宿主证人明确拒绝。还原后 `run-3459/3460` 复绿。
- 本片的 `time->arch` 环内站点从 1 增至 4：既有 `tsc` 两个低层调用加上时钟源查询、选择和回退判据。这是 ADR-304 有意建立的双向边界，基线登记随 ADR 一起收紧；默认 `kvm-pvclock-probe` 关闭，产品路径仍为 PIT-TSC。
- 时钟源改动使既有 AHCI `PxCI=0` 二义性暴露，先按 ADR-305 修完成哨兵。修后 `ahci-scratch` ELF `7aea9510c18f…` 的 `run-2848/run-2849` 连续 PASS。默认与探测两档构建、`check 25/25`。
- 完整矩阵 `build/s7-clocksource-matrix.log` 为 **116 行直接符合 + 1 行偏差**：边沿/消息行 `run-3778` 对同一 `normal` ELF `6036b1b16000…` 报 EXCEPTION；同 ELF 单跑 `run-3835` PASS，按既有环境形状记“不归因”，清除后 **117/117 符合**。本轮另有同 ELF `fault-resource-leak` HANG 由 `run-3587` 清除，不改变最终判定。

## 7. 未决

CPU legacy-only 时钟、KVM PV EOI/IPI、迁移/挂起恢复、vCPU 热插拔、Firecracker virtio-mmio、三云和真机时间行为均不在本 ADR 关闭。只有真实环境证据才能把“本机 KVM 可切换”升级为云平台完成。

权威参考：Linux Kernel Documentation, [KVM-specific MSRs](https://www.kernel.org/doc/html/latest/virt/kvm/x86/msr.html) 与 [pvtime](https://www.kernel.org/doc/html/latest/virt/kvm/pvtime.html)。
