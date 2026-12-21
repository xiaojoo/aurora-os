# ADR-781：接通鼠标滚轮——IntelliMouse 4 字节包切换勘误与正文滚轮回看

状态：已采纳（2026-12-21；WSL `framebuffer` 182/182、`framebuffer,ps2-mouse` 184/184、`check` 57/57、三条变异证红、QEMU/QMP 滚轮向上端到端实测；VMware 内真实滚轮、QMP 滚轮向下、全量矩阵、Miri/CI 未验证）
日期：2026-12-21
关联：ADR-513（IntelliMouse 切换首版）、ADR-779（正文铺满与竖向滚动条）、ADR-780（8px 滚动条与真实鼠标命中、恢复 `+`）

## 1. 背景

用户反馈“鼠标滚动没有实现”。排查发现滚轮**从未端到端接通**：

- 串口里 `mouse: … 设备ID=0x00`——IntelliMouse 切换从未成功，鼠标一直发 3 字节标准包；
- 即便切到 4 字节包，ISR 里 `decode4` 解出的滚轮增量也被 `_w` 直接丢弃，没有任何消费者。

逐一定位到三处根因加一处协议错误：

1. **ISR 抢字节**：`enable` 原本先 `ON.store(true)` 再做命令交换。ISR 与轮询代码共用 0x60 数据口，提前开闸会抢走命令交换的 ACK/ID 字节——这正是设备 ID 读回 0x00 的真凶。
2. **顺序错误**：旧代码把 `switch_to_intellimouse()` 放在 `0xF6`（set defaults）**之前**。`0xF6` 会复位采样率/包长，把刚切换的结果整个取消。
3. **协议错误（插桩定位的真凶）**：旧代码在 `0xF3 0xC8`（200）之后要求读 ID=0x03 才继续序列。但**标准鼠标 ID 本来就是 0x00**，这个前提从不成立，于是魔法序列永远走不完。正确协议是连发 `0xF3 200 → 0xF3 100 → 0xF3 80` 三对之后读 ID，得 **0x03（IntelliMouse，滚轮）或 0x04（Explorer，5 键）** 才代表 4 字节包。

## 2. 决策

### 2.1 `input/mouse.rs`：切换勘误 + 命令交换重排 + 滚轮队列

- **重写 `switch_to_intellimouse()`**：连发三对 `0xF3 <rate>`（200/100/80），中途不读 ID；序列完成后 `0xF2` 读 ID，**仅当 ID=0x03 或 0x04** 才把 `PKT_LEN` 置 4 并复位 `PKT_IDX`。设备不认手势时仍发 3 字节包，不猜。日志 `mouse: IntelliMouse 切换 ID=0x.. 包长=..`。
- **`enable` 重排**：先 `0xF6`（恢复默认）→ 魔法序列 → `0xF4`（开始上报）。命令交换期间 `ON` 保持 false 且 `CTR_AUXINT` 屏蔽（只清 `CTR_AUXDIS` 开 aux 口），整个交换用轮询读回包；交换完成才写回命令字节开 `AUXINT`、`0x20` 读回核对、最后 `ON.store(true)` 开 ISR 闸门。
- **抽出 `write_cmd_byte(want)`**：写 i8042 命令字节（0x60），不等 ACK（本机 QEMU 实测不回），写完排掉杂字节；调用方用 `0x20` 读回核对。
- **滚轮队列**：新增 `WHEEL_DELTA: AtomicI32`。ISR 4 字节分支把 `w != 0` 累加进队列（不再丢弃）；新增公开 `take_wheel() -> i32`（`swap(0, AcqRel)` 取走清零）、`has_wheel() -> bool`（不消费）、`inject_wheel(delta)`（仅供内核用例走与 ISR 同一取事件路径，同 `inject_click` 口径）。
- `decode4` 第四字节低 4 位符号扩展不变：`((p3 & 0x0F) as i8) << 4 >> 4`，0x0F 读作 -1 而非 15。

### 2.2 `display/fbcon.rs`：滚轮 → 回滚行数纯函数

- 新增公开纯函数 `wheel_off_step(off, max_off, wheel) -> u64`：每格滚 **3 行**（`LINES_PER_NOTCH=3`）；`wheel > 0` = 向上滚（回看历史，`off` 增大），`wheel < 0` = 向下滚（回最新，`off` 减小）；两端饱和夹紧到 `0..=max_off`，不绕回；`wheel == 0` 不动。

### 2.3 `main.rs`：滚轮接入 tick

- 新增 `Term::wheel_step()`：`take_wheel()` → `body_scroll_bar()`（单窗才有；平铺分屏返回 `None`）→ `wheel_off_step` → 改 `body_off` → `redraw_body_scrolled()`；`off` 不变则不重画。日志 `正文滚动: 滚轮 {} off={}`。
- `tick` 在 `body_drag` 块之后接入 `wheel_step()`（非拖动期间即时生效）。
- **设置页模态期间当场丢掉滚轮**（`take_wheel()` 丢弃），不让它攒到关页后补跳一段。

### 2.4 不变项

- 默认单窗不分屏；右键 tab 分屏、嵌套布局、分隔线拖动、右键会话菜单、标签溢出横向滚动、正文竖向滚动条拖动、单窗/窗格 `+` 全部保持。
- 不新增 syscall；不改终端输入路径与既有日志契约；不新增 `unsafe`。
- `module-interfaces.toml` 补登记本轮新增顶层公开符号 `fbcon::wheel_off_step`、`mouse::has_wheel`、`mouse::take_wheel`、`mouse::inject_wheel`（`write_cmd_byte`/`switch_to_intellimouse` 为私有，不在顶层符号正则范围内）。

## 3. 判据与负样本

- `kernel/src/ktests/driver/driver.rs::t_mouse_wheel_decode`（`ps2-mouse` 档）：
  - 正向 `decode4(0x08,0,0,0x01)=Some((0,0,0,1))`；**负向试金石** `decode4(0x08,0,0,0x0F)=Some((0,0,0,-1))`（不是 15）；零不误报；同步位不对仍拒绝；3 字节 `decode` 回归保护；
  - **ADR-781 队列断言**：`inject_wheel(2); inject_wheel(-1);` 后 `q1=take_wheel()==1`（累计）、`q2=take_wheel()==0`（取走清零）。
- `kernel/src/ktests/display/mod.rs::t_tile_geom` 新增 `ok_wheel`：`wheel_off_step(0,19,1)==3`、`(3,19,-1)==0`、`(18,19,2)==19`（饱和）、`(1,19,-3)==0`（饱和）、`(7,19,0)==7`（零不动）；日志标签“滚轮步进”。
- 正向读数：
  - `framebuffer`：`build/run-275.log` `ktests: total=182 passed=182 failed=0`、`判定=PASS qemu_rc=33`；
  - `framebuffer,ps2-mouse`：`build/run-276.log` `total=184 passed=184 failed=0`、`判定=PASS qemu_rc=33`、`mouse: IntelliMouse 切换 ID=0x03 包长=4`。
- 变异证红（均在 WSL 工作副本改源，逐条还原；还原后两档 ELF sha 与 run-275/276 一致：`452889a96a02…`/`193787735ffe…`）：
  - **M1** `wheel_off_step` 忽略方向（负也加）→ `build/run-272.log` `滚轮步进=false ⇒ false`、`t_tile_geom -> failed`；
  - **M2** `decode4` 去符号扩展（`(p3 & 0x0F) as i32`）→ `build/run-273.log` `n=Some((0,0,0,15))`、`t_mouse_wheel_decode -> failed`；
  - **M3** `take_wheel` 不清零（`load` 代 `swap`）→ `build/run-274.log` `q2=1`、`t_mouse_wheel_decode -> failed`。（首版 M3 误用 `load(AcqRel)` 触发编译错误“atomic loads cannot have Release or AcqRel ordering”，改 `Acquire` 后才是有效负样本。）

## 4. 验证

- WSL `build --features live-iso`：rc=0，0 warning；内核 **35,051,080 字节**，sha256 `8d492d42e4c0426a21004787141a3bbc75ff2f14a2f57844c1c221b7bf429d17`。
- `python3 tools/aurora.py check`：**57/57** 全 ok；AUI 文档同步 `fbcon.rs` **4 658 行 / 114 个 `pub fn`**（`check-doc-counts` 由 FAIL 转绿）。
- 最终 ISO：`build/release/Aurora-OS-beta-20261221-vscode11.iso`，**39,014,400 字节**，sha256 `5ac261bda3163f7dd4e001977f3687704e9af37e40b67c5603fabecad0b5034e`（WSL `/root/` 同字节；El Torito BIOS 图 1 `/limine-bios-cd.bin` + UEFI 图 2 `/limine-uefi-cd.bin`）。
- QEMU KVM + OVMF 无盘 + QMP（`.scratch/qmp_v11g.py`，串口 `.scratch/v11g-serial.txt`，截图 `.scratch/v11g-*.ppm`）：
  - `mouse: IntelliMouse 切换 ID=0x03 包长=4`——切换首次真正成功；
  - 连续 7 次 `ls` 满屏后，`input-send-event` 注入 `wheel-up`×5（每格 down+up、间隔 2s）：`正文滚动: 滚轮 1 off=3/6/9/12/15`，原始第 4 字节 `p3=0x01`、解码 +1，正文逐格回看历史——**滚轮向上端到端接通**。
- **QMP 滚轮向下未能在本 QEMU 交付（如实记录）**：QEMU 10.2.1 `hw/input/ps2.c` 里 `INPUT_BUTTON_WHEEL_UP → mouse_dz--`、`WHEEL_DOWN → mouse_dz++`，且 `bmap` 不含滚轮键、`ps2_mouse_sync` 只在有增量时发包。实测注入 `wheel-down`（无论先拖到顶再滚、还是慢速 2s/格） guest 侧 `take_wheel()` 恒为 0，无滚轮事件到达；`wheel-up` 则正常。这是 QEMU 输入 emulation 侧的行为，**不是内核解码缺陷**——负向解码（-1）与负向步进（off 减）已由 M2/M3 负样本与 `t_mouse_wheel_decode`/`ok_wheel` 正向断言覆盖。真实硬件/VMware 的滚轮向下仍待目视确认。
- 尚未验证：VMware 内真实滚轮（向上/向下）与方向符号约定；分屏窗格内独立正文滚轮（`body_scroll_bar` 平铺时返回 `None`，滚轮仅单窗生效）；全量 `aurora.py test` 矩阵、Miri、CI；AOCI 索引未更新（AOCI MCP 本会话不可用）。

## 5. 限制与后续

- 滚轮目前只驱动**单窗**正文回看/回最新；平铺分屏窗格尚未接独立 `body_off`/滚轮（维持 ADR-779/780 边界）。
- `body_off` 仍为运行期状态不持久化；切会话、切标签集合或新输出到来都会回到最新行。
- 滚轮方向符号按“正=回看历史”实现，QMP `wheel-up` 实测符合该 UX；QEMU `ps2.c` 的 dz 符号与 QMP 按钮名的映射存在双重反转，真实硬件方向若相反只需翻转 `wheel_off_step` 一处符号，待 VMware 目视裁决。
- 每格 3 行为当前常量；后续若接高分辨率滚轮（REL_WHEEL_HI_RES）或平滑滚动再议。