# ADR-302：S7 RTC/CMOS 只读探测

状态：**已采纳（2026-11-30，S7 RTC 首片）**。关联：ADR-278/301。本 ADR 只增加 `acpi-reset-probe` 内的 RTC/CMOS 只读取证，不新增 syscall、不改 shell `date`、不把 RTC 墙钟接入 TSC 单调时钟。

## 1. 读取契约

- 使用标准 CMOS I/O 端口 `0x70/0x71`，只读 seconds/minutes/hours/day/month/year 与 Status A/B；索引写将 bit7 置位以屏蔽 NMI，探针随后复位，不恢复 NMI。
- Status A bit7(UIP) 置位时按 TSC 单调周期有界等待；超时返回 `UpdateTimeout`，不猜测时间。
- Status B bit2 选择 BCD/二进制，bit1 选择 12/24 小时，bit7(SET) 表示正在设置，均显式处理；12 小时制的 bit7 是 PM。
- 连续两次读取全部时间字段并比较，跨秒不一致则重试；最终仍不稳定返回 `Unstable`。

## 2. 解码与边界

- 纯函数 `decode_time` 校验 BCD 位、秒/分/时/日/月范围与月份天数；年份保留 RTC 两位值，不擅自推断世纪或 Unix epoch。
- `RtcSnapshot` 明确标记 `binary` 与 `hour24`，语义为 WallTime；不得与 `clock::micros` 的 Monotonic 时间互相转换。
- 真实探测另等待秒字段变化，确认 RTC 在走；等待预算由已标定 TSC 给出，标定本身不依赖 RTC。

## 3. 验证

- `rtc-probe` 合成用例覆盖 BCD、二进制、12/24 小时、非法 BCD、非法日期与 UIP 超时形状。
- QEMU 真实 CMOS 读取并记录 WallTime、格式与走时；RTC 与 reset 共用同一判定行，锚点 `rtc-probe:`，同时要求 QEMU trace 中至少四次带 bit7 的 `rtc-index` 写及完整时间寄存器序列，并出现两个不同秒值。
- 变异必须证明：把 BCD 当二进制、忽略 UIP、接受非法日期、清除 NMI 屏蔽位或只保留 OVMF 早期读都会使相应判据红。

## 4. 实现读数（2026-11-30）

- `acpi-reset-probe` 在 ACPI 后由 integration 完成 TSC 标定，再执行 RTC 合成自测与真实走时，最后执行 reset 合成自测与复位；`time` 模块不反向调用 integration。同一判定行要求 RTC 详细 trace、reset 端口写 trace、两类串口锚点与 no-reboot 退出 0。默认档不链接 RTC 代码。
- 真实 QEMU `run-1674` 的独立 RTC 阶段读出 `bcd=26-11-30 08:45:19 binary=false hour24=true 走时=true`；并入 reset 特性后 `run-1898` 读出 `bcd=26-11-30 10:12:49 binary=false hour24=true 走时=true ⇒ true`，reset 自测六格与 `0xcf9/0x0f/8-bit` 写同跑通过，退出 0。
- BCD 当二进制、忽略 UIP、放宽月份天数三种变异分别在 `run-1645/1646/1647` 精确红，还原后复绿。
- 标定失败回退猜测频率、把走时收紧为恰好 +1 秒两种变异分别在 `run-1675/1676` 精确红；当前实现要求有效标定，并允许跨秒/跳秒。
- 首轮合成 UIP 超时夹具的伪时钟不前进，导致探测 HANG；已改为递增时钟并复绿。该问题属于测试夹具，不是 RTC 硬件结论。
- `run-1897` 的 QEMU trace 同时记录 `rtc-index`、`mc146818_rtc_ioport_read` 与 `memory_region_ops_*`；强化判据要求 bit7 屏蔽位、至少四次完整时间序列与两个秒值。真实日志+trace 通过；只保留 OVMF 前缀、空 trace、清 bit7、错误退出码与缺 reset trace 均拒绝。首版仅搜任意 `0x71` 读会被 OVMF 提前命中，已由该负样本证红并替换。
- 首轮完整矩阵 `build/s7-rtc-release-matrix.log` 为 **110/111**，唯一偏差是既有 `virtio-blk` 行的 `t_virtio_async`；同 ELF `9530ea3a…` 单跑 `run-2017` PASS，按环境形状记“不归因”。同时修正该行宿主机判据漏看 QEMU 退出码的量具错误：失败日志在旧判据下误报 PASS，新判据保留 FAIL，证据 `build/s7-rtc-virtio-checker-mutation.log`。
- 第二轮 `build/s7-rtc-release-matrix2.log` 为 **108/111**：notify 锁秩行 HANG、其连带的变体用时红格、S5 长压力标定失败。同 ELF `f6a176ff…` 的 `run-2135` 恢复 EXCEPTION(39)，同 ELF `7f10f697…` 的 `run-2136` 恢复 PASS 且 `spawns=10000 kills=1000 procs=2/2 free=119325/119325`；均记“不归因”。按单次 HANG 必须重跑整链的纪律重跑第三轮。
- 第三轮 `build/s7-rtc-release-matrix3.log` 为 **110/111**，唯一偏差是既有 `FS-03文件ABI` 行的 `t_sdkdemo` 信箱页未映射；同 ELF `d8bfb52a…` 单跑 `run-2254` PASS，按环境形状记“不归因”，清除后 **111/111 符合**。RTC/reset 行 `run-2253` 读出 `bcd=26-11-30 11:55:20`、走时与两类合成自测全真、reset 写 trace 命中并退出 0，证据 `build/run-2253-trace.log`。

## 5. 未验证边界

尚未实现或验证：世纪、时区、Unix epoch、shell `date`、RTC 写回/闹钟、ACPI S5、真实硬件 RTC、Firecracker 与三云。QEMU CMOS 通过不等于真机墙钟通过。
