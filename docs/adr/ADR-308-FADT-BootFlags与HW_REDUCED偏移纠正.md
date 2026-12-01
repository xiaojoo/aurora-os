# ADR-308：FADT `IAPC_BOOT_ARCH` 与 `Flags` 的偏移纠正

状态：**已采纳（2026-12-01，S7f）**。关联：ADR-012a/301/306/307；BACKLOG §604。

## 1. 背景（先写错的那一版，因为它才是本 ADR 的理由）

`kernel/src/bus/acpi.rs` 的 `parse_fadt` 从落地起就把两格读错了，且**错法自洽**：

| 字段 | 旧读法 | ACPICA `struct acpi_table_fadt` 的真实布局 |
|---|---|---|
| Boot Architecture Flags | 偏移 **96** 的 **u32** | 偏移 **109** 的 **u16**（`IAPC_BOOT_ARCH`） |
| HW-reduced | 偏移 **108** 的 bit**19** | 偏移 **112** 的 `Flags` 的 bit**20**（`ACPI_FADT_HW_REDUCED`） |

偏移 96 是 `P_LVL2_LAT`/`P_LVL3_LAT` 那一对 u16（QEMU 填 `0x0FFF`/`0x0FFF` 表示 C2/C3 不支持），
所以旧代码在本机打印的是 `boot_arch=Some(268374015)` = `0x0FFF0FFF` —— 那不是任何标志位，
是两格延迟被当成一个 u32 拼起来了。偏移 108 是 `Century`（本机 `0x32`），bit19 是
`ACPI_FADT_APIC_PHYSICAL`；真正的 `HW_REDUCED` 在 112 的 bit20。

**为什么这一版能活这么久**：本机 `Flags=0x000084a5` 的 bit20 恰好是 0，
于是「读错了格子」与「这台机器不是 HW-reduced」打出同一句 `hw_reduced=Some(false)`。
真机（或任何 ACPI 5.0+ 的 HW-reduced 平台，例如多数 ARM64 与部分低功耗 x86）会**谎报 false**，
而 HW-reduced 是「不要去找 8042/PM1a 这类传统硬件」的总开关——读错就是驱动栈走错路。

`Century` 之所以只占 108 这一个字节：ACPICA 在 `IAPC_BOOT_ARCH` 之前留了 `reserved[3]`，
108..111 是 `Century` + 3 字节保留，112 才是 `Flags`。ADR-307 的世纪读数因此不受本纠正影响。

## 2. 决策

1. `Fadt` 的字段改名为 `boot_flags: Option<u16>` 与 `hw_reduced: Option<bool>`，偏移集中成三个常量：
   `FADT_BOOT_FLAGS_OFF = 109`、`FADT_FLAGS_OFF = 112`、`FADT_HW_REDUCED_BIT = 20`。
2. 解析拆成两个**纯函数** `decode_boot_flags(bytes, revision)` / `decode_hw_reduced(bytes, revision)`：
   入参是字节切片，不碰页表，因此可以在宿主/合成表上被证伪。rev1 的表这两格是保留位，返回 `None`
   （`None` 的语义是「规范上不存在」，不是「读不到」；读不到走 `Truncated`）。
3. `parse_fadt` 只读表头前 116 字节一次（`min(length, 116)`），不足长度的表得到 `None`，不伪造 `false`。
4. 日志行从 `boot_arch={:?}` 改为 `boot_flags={:?}`：**这一格改的是契约**，按仓库约定登记在案。
   现有 119 行判定表没有任何一行读这行日志（`check_acpi_reset` / `check_acpi_s5` / `check_rtc_epoch`
   各有自己的锚点），所以改名的代价是「文档与 grep 要跟上」，不是「判据要重标」。

## 3. 判据（三台仪器）

新内核用例 `t_acpi_fadt_offsets`（`kernel/src/ktests/boot/acpi.rs`）：

1. **合成七格** `acpi::fadt_self_test()`：正确布局读得出；96 的 `0x0FFF0FFF` 不被当成 boot flags；
   108 的 `Century=0x32` 不改变 `Flags` 结论；只置 bit19 时 `hw_reduced=false`；
   `boot_flags` 的 bit8（`NO_CMOS_RTC`）读得出来（证明是 u16 不是 u8）；短表 `Truncated`。
2. **真表第二次读**：用例按字面常量 109/110/112..116 再读一遍这张 FACP，与解析器结果逐位比对。
   合成表与解析器同源，只有真表能把「两边一起错」拆开。
3. **形状格**：`IAPC_BOOT_ARCH` 只定义 bit0..=5，高位出现即判红；偏移 96 那对 u16 必须与 109 的值不同
   （否则这条判据在该机器上分辨不出偏移错误，必须说出来）。

## 4. 实测（2026-12-01）

- 正向 `run-19800`（`elf 578f86538e94`）：`acpi: fadt rev=3 len=244 boot_flags=Some(2) hw_reduced=Some(false)`；
  `acpi-fadt-synthetic: boot=true hw_reduced=true latency_ignored=true century_not_flags=true bit20=true u16=true truncated=true ⇒ true`；
  `acpi-fadt: synthetic=true boot_flags=0x0002 flags=0x000084a5 hw_reduced=false 解析一致=true/true 高6位零=true 96≠109=true ⇒ true`；
  `ktests: total=96 passed=96 failed=0`（改前 95，本片 +1 条用例），QEMU rc=33 PASS。
- `boot_flags=0x0002` 与 QEMU `hw/i386/acpi-build.c` 的 `iapc_boot_arch_8042()`（只有 bit1）逐位相符，
  `Flags=0x000084a5` 与同一文件里 `(1<<0)|(1<<2)|(1<<5)|(1<<7)|(1<<10)|(1<<15)` 的初值相符 ——
  这是**第二份独立实现**（QEMU 自己的 FADT 生成器）对账，不是内核自说自话。

## 5. 负样本（全部实测变红，改回即绿）

| 变异 | 结果 |
|---|---|
| M1 `FADT_FLAGS_OFF` 112→108 | `run-19814` FAIL(35)：合成 `hw_reduced` 格红 |
| M2 `FADT_BOOT_FLAGS_OFF` 109→96 | `run-19815` FAIL(35)：合成 `boot` 格红 + 真表 `解析一致=false` |
| M3 `FADT_HW_REDUCED_BIT` 20→19 | `run-19816` FAIL(35)：合成 `bit20` 格红 |
| M4 `boot_flags` 只读低字节（u16→u8） | `run-19817` FAIL(35)：合成 `u16` 格红 |
| M5 真表按 96 读 boot | `run-19818` FAIL(35)：`boot_flags=0x00ff 高6位零=false 解析一致=false` |

M5 是关键一条：它证明「真表第二次读」不是装饰 —— 合成格全绿时，真表那一条仍然会红。

## 5a. 整链与门禁（2026-12-01）

- 119 行整链 `build/s7f-matrix.log`：**118 行直接符合 + 1 行偏差**。偏差是
  `S1句柄世代不校验必须红`（`fat32-probe,handles,fault-handle-is-live-gen`，ELF `d887a22a2e20`）报
  `CONTENT-MISMATCH(rc=39)` 而期望 `FAIL(rc=35)`；同 ELF 单跑 `run-19944` 为 `FAIL(rc=35)`、
  `t_handle_is_live -> failed`、`ktests: total=155 passed=154 failed=1` ⇒ 按既有纪律记
  **环境形状、不归因**（该行与本片无交集：本片不碰 handles/句柄世代）。
- 四条 ACPI 档各自独立跑过：默认 `run-19813` PASS(33)、`acpi-reset-probe` `run-19808`、
  `acpi-s5-probe` `run-19809`、`rtc-epoch-probe` `run-19810` 均 QEMU-EXIT-0 且各自锚点在
  （`acpi-reset: port=0xcf9 value=0xf width=8 ⇒ true`、`acpi-s5: port=0x604 value=0x2000 width=16 ⇒ true`、
  `rtc-epoch: fadt_century=0x32 century=Some(20) full_year=2026 … ⇒ true`）——本片的字段改名没有碰到任何一行判据。
- `check` **25/25** 全绿（含 `check-unsafe` 的 783 处对账与 `check-module-interfaces` 的新 `test_targets`）；
  `check-doc-numbers` 仍是 `tests=437 fuzz=6 checks=25`（本片无宿主包改动）。

## 6. 影响与回滚

- 正面：HW-reduced 平台不再谎报；`boot_flags` 的值第一次是**规范定义的那一格**。
- 负面：日志字段改名（`boot_arch` → `boot_flags`），旧日志与旧 grep 会失配；`Fadt` 是 `Copy` 结构，
  字段改名对 `main.rs` 与 ktests 各一处调用点有影响（已改）。
- 回滚：三个常量与两个纯函数是全部改动面；把常量改回旧值即可复现旧行为（但那会让 M1..M5 全绿，
  也就是说回滚会**同时**撤掉判据 —— 这正是为什么判据与常量必须一起提交）。

## 7. 未决

真机（M7）上的 `IAPC_BOOT_ARCH` / `Flags` 取值仍未验证；ARM64 的 `ARM_BOOT_ARCH`（偏移 129 的 u16）
本片不解析；`HW_REDUCED` 真正生效后的驱动栈收敛（不探 8042、不找 PM1a）需要独立 ADR。

权威参考：ACPICA `source/include/actbl.h` 的 `struct acpi_table_fadt` 与 `ACPI_FADT_HW_REDUCED`；
QEMU `hw/acpi/aml-build.c::build_fadt`（字段顺序）与 `hw/i386/acpi-build.c`（取值）。
