# ADR-789：live CLI 的 Ctrl+L 清屏与方向键上/下历史命令

状态：已采纳（2026-12-22，接 ADR-786/787/788 与 ADR-369；WSL host `aurora-shell-core` 26/26、`ps2-kbd` run-332 115/115、`framebuffer,ps2-mouse` run-333 184/184、check 57/57；变异 run-334/335 与宿主变异证红并还原；QMP v20 实测；VMware vscode20 启动到提示符）
- 范围：`kernel/src/input/kbd.rs`、`kernel/src/main.rs`、`kernel/src/diag/serial.rs`、`user/shell/src/main.rs`、`user/shell-core/src/lib.rs`、`kernel/src/ktests/display/mod.rs`、`kernel/fixtures/shell.elf`

## 背景

用户要求 live CLI（`aurora@os:~$`）补上终端行编辑常用键：**Ctrl+L 清屏**、
**方向键上/下调取历史命令**，并在 QEMU/VMware 现场可用。

调研确认两处断点（ADR-369 的 `History`/`EscParser` 早已在 `user/shell` 中，但输入到不了）：

1. **方向键在到达 shell 前被内核丢弃**：PS/2 方向键 `E0 48/50` 在 `kernel/src/input/kbd.rs::step`
   解成 `Code::Ui(0x80/0x81)` 进单槽 `UI_KEY`；`kernel/src/main.rs` 面板关闭时
   `let _ = take_ui_key();` 直接扔掉。shell 因而永远收不到 `ESC [ A/B`。
2. **Ctrl+L 到得了 shell 但无人处理**：`apply_ctrl` 把 `l` 压成 `0x0C` 入字符环，但 shell 的读行循环
   没有 `0x0C` 分支；现有 `clear` 命令走 `SYS_FB_CLEAR` 直接写显存，对 live-iso 的
   `fbcon-live`（正文从会话串口镜像环重画）不生效。

## 决策

1. **方向键翻译注入**（`kbd.rs`）：新增 `inject_arrow(k: u8) -> bool`：
   `0x80（上）→ ESC [ A`，`0x81（下）→ ESC [ B`，经 `inject_char` 逐字节进控制台字符环。
   这三个字节是**一次按键的展开**，不计入 `PUSHED` 分账，避免打破
   `字节 = 入环 + 丢弃 + break + 扩展 + 吞掉 + 不映射` 闭合等式。
   注入前检查环内空位 ≥ 3，宁可整段不送也不送半截 `ESC [`；非方向键返回 `true`（已丢弃）。
2. **主循环转发**（`main.rs`）：`menu_modal == false` 时 `take_ui_key()` 取到的键交给 `inject_arrow`
   （环满日志 `键盘: 方向键注入失败 ring_full=1`）；菜单/弹窗打开时仍走 `menu_keys()`，
   UI 模态语义不变。
3. **Ctrl+L 清屏**（`shell-core` + `user/shell`）：
   - `aurora_shell_core::is_ctrl_l(b)` 纯判定 `b == 0x0C`，读行循环与宿主用例共用，便于变异证红。
   - shell 新增 `#[inline(never)] fn ctrl_l(console, b, line, len)`：命中后写 form feed `0x0C`
     到控制台，再重画提示符 `aurora@os:~$ ` 与当前输入行 `line[..len]`；当前编辑缓冲不清空，
     历史游标不清空。独立函数避免 `_start` 生成 `.rodata` 跳转表绝对重定位（ADR-357 教训）。
4. **live 串口镜像识别 form feed**（`diag/serial.rs`）：`mirror_bytes_sid` 遇到 `0x0C` 时
   将当前会话 `MIRROR_POS` 归零（与 `mirror_reset_sid` 同一口径），且不把 `0x0C` 存进环；
   其余字节照原逻辑写入。`0x0C` 仍原样写到 COM1，供真实串口终端清屏。
   live 终端下一拍 `seen_content=(sid,total,tabs)` 变化 ⇒ 整屏重画、`body_off` 归零、旧选区作废，
   画面只剩 shell 重画的提示符与当前行。
5. 不新增 syscall、ABI、锁、unsafe；不动 `mm`/`sched`/`trap` 与既有 `clear` 命令语义。

## 判据与读数（2026-12-22）

- **内核 ktest**（`ktests/display/mod.rs`）：
  - `grab2-sc` 增判据 I：`E0 48` → `UI_KEY=0x80`，`inject_arrow(0x80)` → 环读回 `1B 5B 41`；
    `E0 50` → `0x81` → `1B 5B 42`；非方向键 `0x1B` 不写环。
  - `grab2-sc` 增判据 J：Ctrl(`0x1D`) + `l`(`0x26`) 经 ISR 路径入环为 `0x0C`，不进 `SHORTCUT`；
    松开 Ctrl 后 `l` 复原为 `b'l'`。
  - `tile_geom::ok_clip` 增 form feed 清环：先写 `old1\nold2`（9 B），再写 `x\x0cnew\nline`，
    终态 `len=8`、`total=8`、`newlines=1`、首字节 `n`，`body_view_line` 行 0=`new`、行 1=`line`。
- **宿主测试**：`user/shell-core` 新增 `ctrl_l_is_form_feed_only`（真 0x0C；假 `l`/`\r`/0x03/0x0D），
  `cargo test -p aurora-shell-core` **26 passed**；`docs/BASELINE.md` 与 `docs/baseline-snapshot.json`
  宿主测试总数 1267 → **1268** 同步。

| 跑 | 结果 |
|---|---|
| `run-332.log` `ps2-kbd`（`AURORA_QEMU_QMP=4455`） | **115/115 PASS**，`grab2-sc` 方向键注入=true CtrlL=true ⇒ true，ELF `92d0332c2be3` |
| `run-333.log` `framebuffer,ps2-mouse`（`AURORA_QEMU_QMP=4456`） | **184/184 PASS**，`选区=true 剪贴=true ⇒ true`，ELF `d7ca9534acfc` |
| `run-334.log` 变异 M1（`inject_arrow` 上键 `b'A'`→`b'Z'`） | 114/115，`t_input_grab_scancode_chain -> failed`，还原后复绿 |
| `run-335.log` 变异 M2（镜像 form feed 判断 `0x0C`→`0x0D`） | 182/184，`t_tile_geom -> failed`（另 `t_wake_preempt` 同跑失败，与本次改动无关，未归因）；还原后复绿 |
| 宿主变异 M3（`is_ctrl_l` `0x0C`→`0x0E`） | `ctrl_l_is_form_feed_only` 失败，25 passed / 1 failed；还原后 26/26 |

- **live-iso 构建**：0 警告；内核 35,448,216 B sha256 `6855683f6c86fdd844c39eb8f769fc7ee2e4b93fc6d6bd98c6076c54e34acbcb`；
  `kernel/fixtures/shell.elf` 161,544 B sha256 `a97b43e03a26ad19…`；
  ISO `build/release/Aurora-OS-beta-20261221-vscode20.iso` 39,411,712 B sha256 `c45a5885d0a0ab8ad1e00619a2315df98a75248a6896bd958654f40462076599`。
- **QMP v20**（OVMF q35 KVM，`qmp_v20.py`，`v20-serial.txt`，`v20-0..10-*.png`）：
  - `echo one` / `echo two` 后：`up` 调出 `echo two`（v20-2）、再 `up` 调出 `echo one`（v20-3）；
    `down` 回 `echo two`（v20-4）、再 `down` 回空行（v20-5）；`up`+回车直接执行输出 `two`（v20-6）。
  - 输入 `echo keep` 后 `Ctrl+L`：串口出现 `\x0c` 且立即 `aurora@os:~$ echo keep`；
    v20-7 截图整屏只剩提示符+当前输入行；回车输出 `keep`（v20-8）；
  - 空行 `Ctrl+L`：v20-9 整屏只剩 `aurora@os:~$`；清屏后再按 `up` 仍调出 `echo keep`（v20-10），
    历史跨清屏保留。串口 `\x0c` 计数 = 2。
- **VMware**：`G:\test\Other 64-bit.vmx` 切到 vscode20 ISO，启动 25s 后串口
  `vmware-vscode20-serial.log` 到 `fbcon-live: 帧=512` 且出现 `aurora@os:~$`（截屏 `vmware-vscode20.png`）。
  VM 内真实键盘交互未由代理执行（无输入注入授权），记未验证。
- `check` 57/57。

## 边界与未验证

- 方向键注入要求环内至少 3 个空位；满到只剩 0–2 格时该次方向键不送，不产生半截序列（记日志）。
- 本 ADR 的清屏同时清掉该会话镜像的**全部历史回滚**（不是只清当前屏）；按 form feed 的 `MIRROR_POS=0`
  口径实现，历史命令记录不受影响。
- 仅 PS/2 键盘路径：串口 RX 输入的 `ESC [ A/B` 原本就由 shell `EscParser` 消费；USB HID 键盘未实现，未验证。
- 未跑全量 `test` 矩阵 / Miri / CI；VMware 内实际键入、物理 PS/2 键盘未验证；
  AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。