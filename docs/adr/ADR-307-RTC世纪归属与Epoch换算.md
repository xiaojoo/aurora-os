# ADR-307：RTC 世纪归属与 Unix epoch 换算

状态：**已采纳（2026-12-01，S7e）**。关联：ADR-278/301/302；BACKLOG §603。

## 1. 范围与边界

本片新增默认关闭的 `rtc-epoch-probe` 特性（隐含 `acpi-reset-probe`，因此终态仍是 ADR-301 的复位），
把 ADR-302 明确留下的两项欠账补上：**两位年份的世纪归属**与**民用历 → Unix epoch 秒**。
它不实现时区（`UTC` 是假设，由宿主对账检验）、不实现 NTP/chrony、不把墙钟接入单调时钟、
不改 shell `date`、不新增 syscall。真机 `_S5`/AML、三云时间同步仍记未验证。

## 2. 主流事实与决策

1. **世纪归属**（ACPI 6.x FADT `Century`，ACPICA `struct acpi_table_fadt` 的偏移 108，一个 u8）：
   - 该字段是 CMOS 索引；规范写「0 或 50..FF」，其中 50 是**十进制**，即索引 `0x32`（传统世纪字节），
     `0` 表示平台不提供。本机实测 FADT[108]=`0x32`，CMOS[0x32] 读回 `0x20`（BCD 20）。
   - 有值时按 `世纪 × 100 + 两位年`；无值、或值不在 `19..=21` 时回落到 **70 年窗口**：
     `year < 70 ⇒ 20xx`，其余 `⇒ 19xx`——与 Linux `rtc-cmos` 的 `tm_year < 70 ⇒ +100`（1900 基）等价。
   - 窗口边界（69/70、99）与世纪寄存器的三条分支都各有一格合成判据；只测当年会让整条规则变成装饰。
2. **纪元换算**：`epoch_seconds(year, month, day, hour, minute, second) -> Option<u64>` 用
   Howard Hinnant 的 `days_from_civil`（无月份查表），拒绝月份/日/时/分/秒越界、拒绝闰年规则不符的
   2 月 29（1900/2100 不是闰年、2000 是）、拒绝 1970 之前（返回 `None`，不返回负数或回绕）。
3. **闰年规则升级**：ADR-302 的 `days_in_month(month, year%)` 用两位年取模，在 2100 这类世纪年上
   会把 2 月当 29 天；本片新增 `is_leap(full_year)`/`days_in_civil_month(full_year, month)` 供 epoch 换算，
   ADR-302 的两位年校验保留原状并在此记录：它在 2100 年之前与正确规则等价，到 2100 必须一并替换。
4. **UTC 是假设，不是测量**：锚点里写 `utc=assumed`。RTC 是否真是 UTC 由宿主侧对账检验，
   不得在文档里写成「已确认 UTC」。

## 3. 判据（四台仪器必须互相吻合）

新矩阵行 `RTC 世纪归属与epoch` 同时要求：

1. 串口 `rtc-epoch-synthetic: window century leap anchors continuity rejects ⇒ true`（六格全真）；
2. 串口 `rtc-epoch: fadt_century=… century=… full_year=… civil=… epoch=… 有效=true utc=assumed 合成=true 走时=true ⇒ true`；
3. **Python `calendar.timegm`（第二份独立实现）** 对锚点里打印的民用字段换算出的秒数，必须等于内核打印的 `epoch`；
4. **宿主 UTC 秒**与 `epoch` 的差 ≤ **120 秒**（VM 可能在 RTC 读数与宿主对账之间被调度停顿，这是容差理由）；
5. QEMU trace 里必须存在「NMI 屏蔽位选中 `fadt_century`、再读回该索引」的配对事件，宿主**自己**把读回字节
   按 `rtc-probe` 打印的 BCD/二进制标志重解码成世纪，并要求 `世纪 × 100 + 两位年 == full_year`；
   锚点里的 `century=` 若给出，还须等于宿主重解码值。

第 5 条是关键：FADT 偏移取错时（例如取 109 的 BootFlags 低字节 = `0x02`），窗口规则**往往给出同一个四位年份**，
只有 trace 能分辨「真的读了世纪寄存器」和「碰巧回落到窗口」。

## 4. 实现读数（2026-12-01）

- 首跑 `run-4097` 的合成格红：`century_index` 把规范的「50..FF」当成 `0x50` 比较，而 QEMU 的 FADT 是 `0x32`
  （= 十进制 50），寄存器被判缺席。改成十进制 50 后 `run-4098` 全绿。这条留在文档里，因为它是
  「十六进制与十进制混用」这类最容易被读过去的一类错。
- `run-4098`（`rtc-epoch-probe/elf 9b5fb269af73`）：`rtc-probe` 读出 `bcd=26-12-01 01:48:05`；
  `rtc-epoch: fadt_century=0x32 century=Some(20) full_year=2026 civil=2026-12-01T01:48:05 epoch=1796089685 有效=true utc=assumed ⇒ true`；
  trace 有两次 `rtc-index` 写 `0xb2`（`0x80|0x32`）与 `mc146818_rtc_ioport_read [0x32] -> 0x20`。
- **判据自身的缺陷**：首版 `check_rtc_epoch` 用 `rtc.group(3)` 当 BCD 标志，实际取到的是「月」，
  于是二进制分支是死代码——`bcd_as_binary` 变异**保持绿**把它暴露出来；改用命名组后该变异精确变红。
  这正是「变异能证红色，也能证量具坏」的现场版本。
- 离线变异（同一份 `run-4098` 日志，把宿主时钟钉到 `epoch+20` 以便只测其余格子）：`epoch` 偏一天、
  世纪数字改一位、`century=` 与 trace 重解码不符、`binary=true`、合成格 `rejects=false`、
  去掉 `0xb2` 索引写、空 trace —— **七条全部判红**；宿主时钟偏 10 分钟同样判红。
  未钉时钟时（日志已过期 151 秒）也判红，证明 120 秒宿主界是活的。

## 4a. 整链与门禁（2026-12-01）

- 首次 119 行整链 `build/s7e-matrix.log`：**118 直接符合 + 1 行偏差**。偏差是
  `A3换代码字节⇒16号拒启`（`a3-exec-bad,fat32-probe`，ELF `e7020e9674a5`）报
  `FAIL(35)` 而期望 `PASS(33)`，证人提示「S4b 证人：判=拒/无判=通过/err=-1/合计 四格有一格不成立」；
  同 ELF 单跑 `run-4225` **PASS(33) 19.6s** ⇒ 按既有纪律记**环境形状、不归因**（该行家族在早前矩阵已有同类偏差先例；
  链级 `变体用时偏离中位数` 本轮未触发，故不需要重跑整链）。
- 新行 `RTC 世纪归属与epoch` 与两条 ACPI 行在同一链里均 `PASS(rc=0)` 符合。
- 四档构建（default / `acpi-reset-probe` / `acpi-s5-probe` / `rtc-epoch-probe`）通过；
  六包宿主 **437/437** 不变（本片无宿主包改动）；`check` **25/25**（模块接口 +5 项 `rtc::*`、
  unsafe 零新增、矩阵行 118→119 由 `check-matrix-wiring` 对账）。

## 5. 负样本（预登记）

1. 把 BCD 世纪按二进制解：宿主重解码不符 ⇒ 红（已实测）。
2. 世纪数字错一位（`* 10` 而不是 `* 100`）：合成格与宿主重解码双红。
3. FADT 偏移取 109 而非 108：打印索引变 `0x02`，trace 找不到该索引的配对读 ⇒ 红（即使年份碰巧相同）。
4. 闰年规则退回 `year % 4`：`leap` 格红（2100）。
5. `days_from_civil` 偏一天：`anchors` 格与 Python `timegm` 双红。
6. 宿主时钟与 `epoch` 差超 120 秒：红（已用过期日志与人为偏移各证一次）。
7. 去掉 trace 证人：红（已实测）。

## 6. 未决

时区（本机只按 UTC 假设）、NTP/SLA 校准、RTC 世纪寄存器在**真机**上的取值、QEMU `-rtc base=localtime`
下的行为、`sys_clock_gettime` 产品接口与 `shell date` 由后续 ADR 关闭。

权威参考：ACPICA `source/include/actbl.h` 的 `struct acpi_table_fadt`（Century = 偏移 108）；
Linux `drivers/rtc/rtc-cmos.c` 的世纪与 70 年窗口处理；Howard Hinnant `days_from_civil`。
