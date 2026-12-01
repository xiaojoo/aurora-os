# ADR-301：S7 ACPI reset register 固定字段探测

状态：**已采纳（2026-11-30，S7 ACPI 首片）**。关联：ADR-278。本 ADR 只实现 FADT 固定 Reset Register 的解析与显式探测档重启，不解释 AML、不实现 `_S5` 软关机，也不把 QEMU 重启当作三云验收。

## 1. 解析契约

- FADT 长度至少 129 字节；偏移 116 的 12 字节 GAS 与偏移 128 的 reset value 按小端读取。
- 当前只接受 `SystemIO`、8-bit、bit offset 0、access size 0/1、地址非零且不超过 `u16::MAX`；其它形状返回 `UnsupportedReset`，不猜测。
- 零地址表示没有 reset register；短表返回 `Truncated`。纯函数 `decode_reset` 接收完整 FADT 前缀，合成用例覆盖有效、缺席、错宽度、错地址空间、错 bit offset 与截断。
- 不受支持的 reset 形状保存在探测档的 `Fadt.reset_error`，不使该档的 ACPI 初始化失败；只有显式 reset 探测阶段要求 `reset` 必须存在。

## 2. 探测路径

- 新增 `acpi-reset-probe` 特性；reset 类型、FADT 字段、解析与自测全部门控在该特性内，默认/A3 档不链接这些代码。探测档在 ACPI 初始化后先跑合成自测，再读取 `Summary.fadt.reset`，打印 `acpi-reset:` 锚点并写 `serial::out8`。
- 写入后进入 `trap::halt_forever`；QEMU 使用既有 `-no-reboot`，复位成功时宿主观察到退出码 0。默认档不执行写端口。
- 判定表新增独立行，必须同时满足串口合成自测、写入锚点、QEMU `memory_region_ops_write` 中匹配 `lpc-reset-control` 的端口/值/宽度记录与退出 0，避免把三重故障或普通退出当复位成功。

## 3. 实现读数（2026-11-30）

- 最初把 reset 解析与 Fadt 新字段放进默认档，导致 `a3-exec-bad,fat32-probe` 同 ELF `9b0c8e2b…` 连续两次 HANG；按特性隔离后 `run-1505` **186/186 PASS**，默认档 `run-1506` **95/95 PASS**。
- 隔离后的 reset 探测 `run-1507/1509` 合成自测六格全真，并读到 `port=0xcf9 value=0x0f width=8`；QEMU trace 同时记录 `memory_region_ops_write ... addr 0xcf9 value 0xf size 1 name 'lpc-reset-control'`，进程以 0 退出。
- 把宽度从 8 改成 16，`run-1508` 的 `bad_width=false` 精确红并在写端口前退出 35；还原后 `run-1509` 复绿。
- 三仪器判据自测：真实日志+trace 通过，空 trace 与错误退出码拒绝；把判据改成忽略 trace 后空 trace 断言精确红，还原复绿，证据 `build/s7-acpi-trace-mutant.log`。
- 最终 111 行矩阵当轮 110/111，唯一既有 `ahci-scratch` 高 LBA 行失败；同 ELF `625b5fc8…` 单跑 `run-1627` **104/104 PASS**，记“不归因”，清除后 **111/111 符合**。reset 行 `run-1626` 三仪器通过并退出 0，证据 `build/s7-acpi-isolated-matrix.log` / `build/run-1626-trace.log`。ADR-302 后将 RTC 读 trace 并入同一 `ACPI reset / RTC 双探测` 行，行数保持 111；最终第三轮矩阵同 ELF 清除后 **111/111 符合**，合并行 `run-2253` 通过。

## 4. 未验证边界

尚未实现或验证：DSDT/AML `_S5`、PM1 睡眠状态、RTC/UIP/BCD、Firecracker、三类云关机/重启、真实硬件复位。FADT reset 只覆盖本机 QEMU 的固定寄存器形状。
