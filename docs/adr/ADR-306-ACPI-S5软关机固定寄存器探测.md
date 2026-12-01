# ADR-306：ACPI S5 软关机固定寄存器探测

状态：**已采纳（2026-12-01，S7d）**。关联：ADR-019/137/278/301/302；BACKLOG §603。

## 1. 范围与边界

本片新增默认关闭的 `acpi-s5-probe` 特性，只验证 FADT `PM1a_CONTROL_BLOCK` 固定 GAS 的解析、一个 `out16` 寄存器写，以及 QEMU/OVMF 对软关机请求的响应。它不解释 DSDT/AML，不读取 `\_S5` Package，不实现 PM1b、S3/S4、电源按钮、RTC 唤醒或产品级 `reboot/poweroff` syscall。

探测档使用固定值 `0x2000`（`SLP_EN=bit13`、`SLP_TYPa=0`）。本机事实只有这一条：写该值后 QEMU 以退出
码 0 结束，即**本机 `\_S5` 类型为 0**——我们没有读 DSDT/AML，也不宣称别的机型或三云能用同一类型关机
（真机 `_S5` 取值、PM1b、S3/S4 记未验证，外部证据门槛仍按 ADR-278）。

## 2. 主流事实与决策

1. 从 FADT 偏移 **172** 读取 12 字节 `X_PM1a_CNT_BLK` GAS（space/width/bit offset/access = 172..175，
   64 位地址 = 176..184）；FADT 表长不足 184 记 `Truncated`。字段布局按 ACPICA
   `source/include/actbl.h` 的 `struct acpi_table_fadt` 计算，并本机实测对账：偏移 36 = FACS
   `0x1fbdd000`、40 = DSDT `0x1fb7a000`、46 = SCI `9`、48 = SMI 命令口 `0xb2`、56 = PM1a 事件块
   `0x600`、64 = PM1a 控制块 `0x604`，与偏移 172 的 GAS 地址同为 `0x604`。
   **不取偏移 64 的 32 位 legacy 字段**：它没有访问宽度，按它写会把 16 位寄存器拆成两次字节写。
   地址为 0、Space 非 SystemIO、bit width 非 16、bit offset 非 0、地址越出 16 位端口空间时返回
   `UnsupportedPm1Cnt`，不猜端口。本机 QEMU/OVMF 的该 GAS `access_size=0`（未定义），
   因此只接受 `access ≤ 3`，不要求它等于某个具体宽度。
2. 使用 QEMU ICH9 的 16-bit ACPI PM 寄存器访问。`tools/aurora.py` 需新增宿主侧 trace 判据：
   ```text
   memory_region_ops_write ... name 'acpi-cnt'
   value=0x2000
   size=2
   ```
   并要求该跑不出现 `lpc-reset-control`，把“软关机”和 ADR-301 的“硬件复位”分开。
3. `serial::in8/out8` 只有字节宽度；新增 `serial::out16`，一次 `OUT` 写两个字节，不拆成两次 8-bit 写。该函数只接受固定端口常量范围与值形状，登记 unsafe 白名单、上下文、并发规则与生命周期；不改变现有字节接口。
4. 探测在 FADT 解析后运行，先执行固定 GAS 合成自测，再写 `PM1a_CNT + SLP_EN`，随后 `trap::halt_forever()`。成功形状由 QEMU `-no-reboot` 下的退出码 0 提供，但退出码本身不是充分判据：三串口锚点、trace 写与 absence-of-reset 必须同时成立。
5. `acpi-s5-probe` 与 `acpi-reset-probe` 互斥，防止同一停止点同时请求 reset 和 power-off；两特性各自生成一个矩阵判定行。判定表从 117 增至 **118**。

## 3. 备选方案

- **继续扩展 `acpi-reset-probe`**：RTC 片曾复用该边界，但 S5 的终态动作与 reset 相反，二者合用会让“缺少 reset trace”变成隐式条件，降低可审计性。
- **先实现 AML/`_S5` 扫描**：这是真机所需，但本机 QEMU 已给出固定寄存器形状；先做 AML 会在没有寄存器正样本的情况下扩大解释器风险，且无法关闭本机“关机成功”判据。
- **以 QMP system_powerdown 替代**：那测的是宿主控制面，不证明 guest 主动写 ACPI 寄存器，不能作为内核 S5 通过证据。

## 4. 影响

正面：关闭 S7 “关机成功”在本机可测的部分，给 ADR-137 的 `reboot/poweroff` 产品接口提供寄存器事实；不触碰时钟、调度、页表或存储语义。

负面：新增一个默认关闭 Cargo 特性和一行矩阵，可能改变变体布局；必须对 default、A3、AHCI 与两个 ACPI 探测档做布局回归，不能只测正向档。新增一次 `out16` 与 unsafe 白名单项，需要专门让安全位错的负样本。

## 5. 验收与负样本

- 合成自测六格：有效 GAS、长度不足、非 SystemIO、宽度非 16、bit offset 非 0、地址越界。每一格单独变异必须让该行红。
- 正向矩阵：`acpi-s5: port=... value=0x2000 width=16 ⇒ true`、`acpi-s5-synthetic: ... ⇒ true`、trace 有 `acpi-cnt` 的 16-bit `0x2000` 写且无 `lpc-reset-control`，QEMU rc=0。
- 负样本：
  1. 把 `SLP_EN` 错写为 bit12，须不再以软关机退出；
  2. 把 `SLP_TYP` 移位错一档，须由 trace 值判红；
  3. 让解码器接受非 SystemIO 宽度，须由合成格判红；
  4. 删除 trace 判据，须由宿主机证人判红；
  5. 只出现 OVMF 早期 ACPI 访问而无内核写，须拒绝。
- 完整门禁：default、`acpi-reset-probe`、`acpi-s5-probe` 三档构建；`check 25/25`；118 行矩阵；
  同 ELF 环境偏差按既有纪律清除。真机 `_S5` AML、PM1b、三云关机仍不通过本 ADR 宣称完成。
- 两档 ACPI 探测在 `stage_acpi_and_pci()` 之后立即进入终态动作（复位/断电），**不会走到 ktests 阶段**，
  与 ADR-301 同形状。因此本片的内核侧证据是：终态前的合成自测六格 + 矩阵判定行本身，不是 `.ktests` 用例。

## 5a. 实测记录（2026-12-01）

- 正向：`run-3847`（`acpi-s5-probe/elf fc3400d76b0c`）串口 `acpi-s5-synthetic: … ⇒ true` 与
  `acpi-s5: port=0x604 value=0x2000 width=16 ⇒ true`，trace 有
  `memory_region_ops_write … addr 0x604 value 0x2000 size 2 name 'acpi-cnt'`、无
  `lpc-reset-control`，QEMU 退出码 0；`check_acpi_s5(0, …) = true`。证据
  `build/run-3847.log`、`build/s5-final-trace.log`。
- 字段形状曾按偏移 60 猜错过一次：那一跑 `error=Some(UnsupportedPm1Cnt)` 且判定 FAIL，
  临时 dump 出的 FACS/DSDT/SCI/SMI/PM1a 端口五个已知值把偏移钉到 172（见 §2.1）。
  这条留在这里是因为它正是“文档里的偏移会过期”的现场版本。
- 变异证红（全部用判定行同一个 `check_acpi_s5`）：
  1. `out16` 值改 `0x1000`（缺 `SLP_EN`）：`run-3844` HANG、rc=-1，trace 只有 `value 0x1000`
     ⇒ 判据 False。串口锚点仍是 `value=0x2000`，证明退出码与 trace 不是装饰。
  2. 解码去掉 `space != 1`：`run-3845` 合成格 `bad_space=false ⇒ false`，内核 fatal、FAIL
     ⇒ 判据 False。
  3. 日志锚点把 `width=16` 写成 `width=8`（寄存器动作不变，仍软关机 rc=0）：`run-3846`
     ⇒ 判据 False，日志契约本身是判据。
  4. 去掉 trace 证人（同一份正向串口日志 + 空 trace）：⇒ 判据 False。
  5. 离线在正向 trace 追加 `lpc-reset-control` 一行：⇒ 判据 False；同一判据对原始 trace 仍 True。
- 互斥负样本：`build --features acpi-reset-probe,acpi-s5-probe` 以
  `compile_error!("acpi-reset-probe 与 acpi-s5-probe 的终态动作相反，不能同档启用")` 变红；
  重复 `--features` 旗标只保留最后一个，故两特性必须写成逗号列表。
- 回归：`acpi-reset-probe` 档 `run-3842` 仍以退出码 0 复位；default/两探测档构建通过；
  六包宿主 **437/437** 不变（本片无宿主代码）；`check` **25/25**（`diag/serial` U1 2→3、
  普查总计 781→782、模块接口新增 `acpi::pm1a_cnt_self_test` 与 `serial::out16`）。
- 变异—还原后重建成 `fc3400d76b0c`，与首轮 `b687f3bd13c2` 不同 sha：同一份源码不等于同一个 ELF
  （既有纪律），判定不依赖 sha 相等。
- 整链：第一条 118 行 **116 直接符合 + 2 行偏差**，两行偏差是同一件事——
  `block-notify,fault-notify-lock-rank` 停在 120.0s（恰等于预算，最后一条 `t_log_read -> ok`），
  既是 `通知锁秩绕过必须升L4` 的 HANG，也让链级 `变体用时偏离中位数` 报 27.98x。
  同 ELF `0706bffd17ae` 单跑 `run-3972` **EXCEPTION(rc=39) 用时 4.3s**，正是该行的期望值
  ⇒ 按“环境形状”记**不归因**，判据不动。第二条 118 行整链 **118/118 全部符合、零偏差**
  （`build/s5-matrix2.log`），其中 `ACPI S5 软关机` 与 `ACPI reset / RTC 双探测` 两行均
  `PASS(rc=0)` 符合。


## 6. 未决

`sys_reboot`/产品 shell 关机入口、完整 AML 解释器、`\_S5` Package 动态取值、PM1b 分写、S3/S4、ACPI wakeup 与真实电源管理由后续 ADR 关闭。

权威参考：ACPICA `source/include/actbl.h` 的 `struct acpi_table_fadt`（字段偏移的算账依据，FADT V3 长 `0x0F4`=244）；
ACPI Specification 的 FADT `X_PM1a_CNT_BLK` 与 PM1_CNT 位定义；QEMU `hw/acpi/core.c` 的 `acpi_pm_cnt_write` 与 `hw/i386/acpi-build.c` 的 FADT/DSDT 构建。
