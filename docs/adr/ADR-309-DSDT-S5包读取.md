# ADR-309：从 DSDT 的 `_S5` 包读出 SLP_TYPa

状态：**已采纳（2026-12-01，S7g）**。关联：ADR-306/307/308；BACKLOG §605。

## 1. 背景

ADR-306 的 `acpi-s5-probe` 里有一句注释：「QEMU/OVMF 本机 DSDT 的 `\_S5` 固定为类型 0」，
然后写死 `out16(port, 0x2000)`。**那句话没有任何代码在验证它** —— 它是从一次人工反编译里抄来的。
本片把「抄来的」变成「读出来的」：自己从固件的 DSDT 里找 `_S5`、解出 `SLP_TYPa`，
再由宿主机把它与 `acpi-s5-probe` 实际写进去的那个值对账。

## 2. 决策

1. 新增默认关闭的 `dsdt-s5-probe = ["acpi-reset-probe"]`：沿用 ADR-301/307 的终态（复位、rc=0），
   **只读、只打印**，不改 `acpi-s5-probe` 的任何行为。
2. `acpi::dsdt_s5()`：从 FADT 取 `X_DSDT`(偏移 140, u64)，为 0 时退回 `DSDT`(偏移 40, u32)；
   表头必须是 `DSDT`、长度 ≥36 且 ≤ `DSDT_MAX_BYTES`(256 KiB)；**整表校验和必须为 0**，
   否则报 `DsdtChecksum(实际和)`。
3. `acpi::find_s5(bytes)` 是**纯函数**：扫 6 字节模式 `08 5F 53 35 5F 12`（NameOp + `_S5_` + PackageOp）。
   三条拒绝：零命中 `S5Absent`、多于一处 `S5Ambiguous(n)`、包形状不对 `BadS5Package`。
   名字段是 4 字节定长，这条模式不会跨进不存在的 `_S5X` 写法。
4. 包解析只接受 1 字节 PkgLength（前导两位为 0）、`NumElements == 4`、四个元素都是 AML 整数算子
   （`0x00/0x01/0xFF/0x0A/0x0B/0x0C/0x0E`），其它算子直接 `BadS5Package` —— **不把任意字节当数字**。
5. `SLP_TYPa`/`SLP_TYPb` 必须 ≤7（PM1_CNT 的 bit10..=12 只有 3 位），否则 `SlpTypeRange`。
6. 读表按 256 字节分块、保留 5 字节尾巴（模式可能跨块），不一次性开整表缓冲（ADR-018/026 的堆纪律）。

## 3. 判据（两台仪器）

新矩阵行 `DSDT _S5 包与 acpi-s5 常量对账`，三件事同时成立：

1. 串口 `dsdt-s5-synthetic: … len=true ⇒ true`（八格合成自测）；
2. 串口 `dsdt-s5: slp_typa=… slp_typb=… name_off=0x… len=… 校验和=0 唯一命中=true ⇒ true`，且 `len ≥ 36`；
3. **`slp_typa` 必须等于另一跑 `acpi-s5-probe` 写进去的值反推出的 `(value >> 10) & 0x7`**。

第 3 条是关键：它不是「读到了某个数」，而是「两跑独立证据给出同一个数」。
`acpi-s5-probe` 写的是硬编码常量，`dsdt-s5-probe` 从固件读；不等就说明其中一边错了。

## 4. 实测（2026-12-01）

- `run-19981`（`elf 6d8f647edc17`）：`dsdt-s5-synthetic: hit=true absent=true ambiguous=true truncated=true
  arity=true range=true bad_op=true len=true ⇒ true`；
  `dsdt-s5: slp_typa=0 slp_typb=0 name_off=0x1fdf len=8700 校验和=0 唯一命中=true ⇒ true`，QEMU-EXIT-0（rc=0）。
  DSDT 8700 字节、整表校验和为 0。
- 正向宿主判据 `check_dsdt_s5(...) == True`（同两跑日志，离线复算）。
- **本片两次抓到自己的 bug，都留在文档里**：
  1. 首版 `S5Info.len` 填的是解包窗口长度（32），宿主机判据当场读出 `len=32` 并拒绝；
     改为从 `find_s5_stream` 显式传入真表长后才变成 8700。
  2. 给合成自测加第八格 `len` 之后，宿主机那条 `dsdt-s5-synthetic` 正则仍写着七格，
     于是**正向也被判红**；变异矩阵第一次跑因此全红——量具坏了，看起来像被测物坏了。
     补齐正则后正向 `True`、变异各自精确红。

## 5. 负样本（变异证红，全部实测）

| 变异 | 结果 |
|---|---|
| M1 零命中当成功 | `run-1997x` FAIL(35)：合成 `ambiguous=false` |
| M2 不查 arity | FAIL(35)：合成 `arity=false` |
| M3 SLP 上界 7→15 | FAIL(35)：合成 `range=false` |
| M5 表长写成窗口长 | `run-19989` 内核仍 rc=0，但**宿主判据 false**（`len=32 < 36`）—— 判据比退出码更严 |
| M6 宿主掩码 0x7→0xF | 宿主判据 false（掩码放宽后与写入值反推的期望不再一致） |
| M7 内核 SLP 上界 7→8 | `run-19992` FAIL(35)：合成 `range=false`，`dsdt-s5: 合成解析自测失败` |

## 5a. 整链与门禁（2026-12-01）

- 120 行整链 `build/s7g-matrix.log`：**120/120 全部符合、零偏差**（本片把判定表从 119 加到 120）。
  新行 `DSDT _S5 包与 acpi-s5 常量对账: PASS(rc=0) 期望 PASS(rc=0) -> 符合`；
  三条既有 ACPI 行（`ACPI reset / RTC 双探测`、`ACPI S5 软关机`、`RTC 世纪归属与epoch`）同链均 PASS。
- 默认档 `run-19995` PASS(33)、`ktests: total=96 passed=96 failed=0`（本片不加内核用例，只加探测档与矩阵行）。
- 五档构建通过：default / `acpi-reset-probe` / `acpi-s5-probe` / `rtc-epoch-probe` / `dsdt-s5-probe`。
- `check` **25/25**（`check-module-interfaces` 新增 6 条 `acpi::*` 公共符号；`check-unsafe` 783 处不变 —— 
  `dsdt_s5` 走既有的 `read_bytes`/`checksum`，没有新增 `unsafe`）。
- 新增矩阵行由 `check-matrix-wiring` 与 `check-verdict` 双向对账通过。

## 5b. 补记：把「校验和那一格」补成可证伪（2026-12-01，同轮）

5 节末尾原本写着「跳过 DSDT 校验和这条变异在本机变不绿也变不红，所以那一格**未验证**」。
这句话是对的，但结论下错了：**不可证伪的判据应该被改造成可证伪的**，而不是被记成一条欠账。

改法：把「验表 + 找 `_S5`」提成纯函数 `find_s5_in(bytes)`，并加 `seal_checksum(&mut [u8])`。
合成夹具因此可以是**带 36 字节真表头的整表**，自己造合法/非法校验和；`dsdt_s5()` 仍走读内存那一路，
但它与自测共用 `find_s5` 的判定逻辑。

- 自测从八格扩到**九格**：`hit checksum absent ambiguous bad_len arity range bad_op sig`。
  新增的 `checksum` 格：封好的表必须通过；把 OEM Table ID 改一个字节（`0x53 ^ 0x01`）必须报 `DsdtChecksum`。
- 顺带修掉三格**本来就空转**的旧夹具：`absent` 用的 `table_with(&[], 36)` 仍会写模式（恒为假）、
  第二处 `_S5` 落在声明长度之外（扫不到）、`bad_len` 的截断点没切进包体。
  这三格在旧版里全都恒为真 —— 与 ADR-309 §4 记的两次自捕是同一类错，只是这次是被新夹具逼出来的。
- **M8 实测变红**：把 `find_s5_in` 的 `sum != 0` 判断去掉，`run-20127` FAIL(35)，
  合成行 `checksum=false`，其余八格仍真 —— 精确指向被删的那一格。
- 正向 `run-20125`：`dsdt-s5-synthetic: hit=true checksum=true absent=true ambiguous=true bad_len=true arity=true range=true bad_op=true sig=true ⇒ true`，
  `dsdt-s5: slp_typa=0 slp_typb=0 name_off=0x1fdf len=8700 校验和=0 唯一命中=true ⇒ true`，QEMU-EXIT-0。

**整链**：`build/s7g2-matrix.log` **120/120 全部符合、零偏差**；默认档 `run-20130` PASS(33)、`check 25/25`。

**仍未验证**：真机 DSDT 的校验和是否为 0（本机是）、真机上真的出现坏表时会不会走到 `DsdtChecksum` 这条分支；`SLP_TYPa≠0` 的机器。

## 6. 诚实的边界

- **「跳过 DSDT 校验和」那条**已由 5b 补成可证伪（M8 `run-20127` 精确红）；
  这条原本记的「未验证」因此**关闭**，但只关闭到「合成表上可证伪」这一层 ——
  真机上出现坏表时会不会走到这条分支，仍未验证。
- `_S5` 的**作用域**本片不解释：多于一处就拒绝（`S5Ambiguous`），不判断哪个在 `\_SB` 下。
- `_S5` 可能是 `Method` 而不是 `Name`：本片只认 `Name(_S5, Package)` 这一种编码，
  真机上若出现方法形式会报 `S5Absent` —— 那时需要 AML 解释器（ADR-012b）。
- 真机（M7）上的 DSDT 仍未验证。

## 7. 未决

AML 解释器（ADR-012b）与 `_S5` 作用域解析；`SLP_TYPa≠0` 的机器；坏校验和 DSDT 的注入路径；
以及是否把 `acpi-s5-probe` 的常量改成从 DSDT 读 —— **那要改一条已验过的判据的取值来源，需要单独裁决**。

权威参考：ACPI 6.5 §7.3.4.1（`_S5` 包）、§5.2.9（DSDT）；QEMU `hw/i386/acpi-build.c` 的
`aml_package(4)` + `aml_name_decl("_S5", pkg)`；ACPICA `actbl.h` 的 `X_DSDT`/`DSDT` 偏移。
