# ADR-310：MCFG 总线区间——`start`/`end` 是两个字节，不是 u16

状态：**已采纳（2026-12-01，S7h）**。关联：ADR-012a/308；BACKLOG §606。

## 1. 背景：一个「恰好等于正确值」的错误

`parse_mcfg` 从落地起就长这样：

```rust
let base = read_u64(t.va + 44)?;
let bus  = read_u16(t.va + 52)?;   // ← 这是 SegmentGroupNumber，不是总线号
Ok((base, bus, bus))              // ← end_bus 直接抄了 start_bus
```

两处错：

1. **`end_bus` 从来没被读过** —— 函数返回 `(base, bus, bus)`，于是 `Summary.mcfg_bus_end` 恒等于 `mcfg_bus_start`。
   本机 QEMU 的 MCFG 声明 `StartBus=0`、`EndBus=255`，内核却只映射了 **1 条总线**的 ECAM 窗口（1 MiB）。
   日志里 `bus=0..0` 看起来完全正常，因为**单总线机上这个错误与正确值完全相同**。
2. **字段宽度错**：ACPICA `acpi_mcfg_allocation` 是
   `base(u64) / segment(u16) / start_bus(u8) / end_bus(u8) / reserved(u32)` = 16 字节，
   而 `read_u16(52)` 读的是 `segment`。

本片修的是第 1 条；第 2 条是在修的过程中**被实测逼出来**的（见 §4）。

## 2. 决策

1. 五个字段偏移写成常量：`MCFG_BASE_OFF=44`、`MCFG_SEGMENT_OFF=52`、`MCFG_START_BUS_OFF=54`、
   `MCFG_END_BUS_OFF=55`、`MCFG_RESERVED_OFF=56`，记录长度 `MCFG_RECORD_BYTES=16`。
2. 纯函数 `decode_mcfg(bytes) -> (base, start, end)`：
   - 长度字段必须**正好覆盖整数条记录**（`(len-44) % 16 == 0`），否则 `BadMcfgLength`；
   - `Reserved` 必须为 0，否则 `BadMcfgReserved`；
   - `end >= start`，否则 `McfgBusRange`；
   - `end <= 255`，否则 `McfgBusTooHigh`。
3. `parse_mcfg` 把真表整读进栈上 128 字节再交给纯函数 —— 自测与真跑走**同一条**判定路径。
   本机表长 60 字节。**多段表会被 `BadMcfgLength` 拒绝**这句是错的（2026-12-04 更正）：
   2~5 段（表长 76~124）会**被接受但只解析第一条**，6 段以上才因 `Truncated` 拒启。见 §6 补记。
4. 新内核用例 `t_acpi_mcfg_segments`：合成七格 + 对真 MCFG 按字面常量 54/55 再读一遍。

## 3. 读数（前后对比）

| | 改前 | 改后 |
|---|---|---|
| `acpi: mcfg` | `bus=0..0` | **`bus=0..255`** |
| `pci: ECAM` | `span=1 MiB` | **`span=256 MiB`** |
| ktests | 96/96 | **97/97**（+1 条） |
| 判定 | PASS(33) | PASS(33) |

`run-20256`（改前）与 `run-20260`（改后）是同一份代码的两个方向；`acpi-mcfg-synthetic` 七格全真、
`acpi-mcfg: synthetic=true 解析=0..255 真表=0..255 一致=true 有序=true 可分辨=true ⇒ true`。

## 4. 两次自捕（都是实测逼出来的）

**第一次：按 u16 读总线号直接把内核打死。**
首版把 `start`/`end` 都当 u16 读（偏移 54/56）。本机 `EndBus=0xFF` 后面跟着 `Reserved=0`，
按 u16 读 `end@56` 得到 `0x0000`，于是 `end(0) < start(0x00FF=255)` ⇒ `McfgBusRange`，
`parse_mcfg` 返回 `Err`，`init` 直接 panic —— `run-20257` EXCEPTION(39)。

定位手段是**加一行十六进制 dump**（`mcfg-dump: len=60 b44=000000e0 b48=00000000 b52=000000ff b56=00000000`）：
`b52..56 = 00 00 00 ff` 说明 `segment=0`、`start=0`、`end=0xFF` —— 总线号是**两个连续字节**，
不是两个 u16。dump 用完即删，没留在代码里。

**第二次：`end` 的宽度错误在本机上不可证伪 —— 而这是对的。**
改成 u8 后重跑变异 M2（把 `end` 改回 u16 读）：**仍然绿**。
原因：`Reserved` 必须为 0（合法表如此），所以 `bytes[56] == 0`，
`u16::from_le_bytes([end, 0])` 恒等于 `end`。也就是说 **`end` 按 u8 还是 u16 读，在合法表上结果完全相同**。

而 `start` 不同：`u16::from_le_bytes([start, end])` 会把 `end` 并进高字节 —— 变异 M5 让
`ktests: total=97 passed=49 failed=99`，整条 PCI 枚举链崩掉。

**所以这两个字段的宽度错误是不对称的**：`start` 错了立刻炸，`end` 错了永远看不出来。
本片把这条不对称如实记下来，而不是为了「让变异变红」去调整检查顺序（那才是给判据注水）。

## 5. 负样本

| 变异 | 结果 |
|---|---|
| M1 `end` 退回 `start`（原 bug） | FAIL(35)：`解析=0..0 真表=0..255 一致=false`，97/96/1 |
| M3 不查 `Reserved` | FAIL(35)：合成 `reserved=false` |
| M4 不查 `end < start` | FAIL(35)：合成 `inverted=false` |
| M5 `start` 按 u16 读 | FAIL(35)：合成 `ok=false`，**ktests 49/99** |
| M2 `end` 按 u16 读 | **仍绿 —— 见 §4，这是正确的结论，不是判据失效** |

## 6. 诚实的边界

- **多段 MCFG 不解析**：本片只认第一条记录。`len` 不是 `44+16k` 的表报 `BadMcfgLength`
  —— 但**这条闸对合规真表从不生效**（合规表必然满足它）。
- **2026-12-04 更正（原文两句都错）**：原文写"真机若有多个 PCI host bridge，现在会被拒绝而不是
  静默只用第一段 —— 拒绝比猜好，但那意味着这类机器起不来"。按代码复算：
  `parse_mcfg` 的闸是 `60..=128` 字节栈缓冲，所以 **2~5 段（表长 76~124）被接受**，
  只映射第一条记录的 ECAM 窗口 ⇒ **这类机器能启动，但只看得见第一个 host bridge**；
  6 段以上才拒启，且原因是 `Truncated`（超 128 字节缓冲）而非 `BadMcfgLength`。
  这个差别决定运维该不该布这类机器：它不是"起不来"，是"能起来但总线少一半"。
  多段解析要等 M5 的 PCI 枚举，属独立切片。
- `SegmentGroupNumber` 读了但没用（偏移 52 只登记不用）：本内核只支持 segment 0。
- 真机 MCFG 未验证；`MAX_ECAM_BUSES` 上限（`pci::init` 里的 `.min()`）是否够用未验证。
- 本机 `span=256 MiB` 的 ECAM 映射**确实成功了**，但只有 bus 0 上有设备 —— 扫描范围变宽不代表扫到了更多东西。


## 8. 整链与门禁（2026-12-01）

- 120 行整链 `build/s7h-matrix.log`：**119 行直接符合 + 1 行偏差**。
  偏差是 `A2越界argv被校验拒`（`a2-exec-bad`，ELF `fa3d828caae5`）报 `FAIL(35)` 而期望 `PASS(33)`；
  同 ELF 单跑 `run-20395` **PASS(33)** ⇒ 按既有纪律记**环境形状、不归因**（该行与本片无交集：本片只碰 MCFG）。
- 默认档 `run-20260` PASS(33)、`ktests: total=97 passed=97 failed=0`（改前 96）。
- `check` **25/25**（`check-unsafe` 783→784：`t_acpi_mcfg_segments` 的真表第二次读；
  `check-module-interfaces` 新增 `acpi::decode_mcfg` / `acpi::mcfg_self_test` 与 `t_acpi_mcfg_segments`）。
## 7. 未决

多段 MCFG 与 `segment != 0`；`MAX_ECAM_BUSES` 的容量依据（应按 `capacity-baseline.toml` 复核）；真机 ECAM。

权威参考：ACPI 6.5 §5.2.25.1 与 `acpica/source/include/actbl1.h` 的 `struct acpi_mcfg_allocation`；
QEMU `hw/i386/acpi-build.c::acpi_get_mcfg`（`PCIE_HOST_MCFG_SIZE` 决定 `nr_pcie_buses`）。
