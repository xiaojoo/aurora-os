# ADR-868：参考 Qalculate! GTK 重做独立可插拔计算器 `aui-qalc`

状态：已采纳（2026-12-27，用户要求「参考这个项目，把计算器也重新实现 https://github.com/Qalculate/qalculate-gtk.git」）
- 范围：新增独立 crate `crates/aui-qalc`（no_std、零堆、零 `unsafe`，只依赖 `aui-core`）；`crates/aui-desktop` 默认开启 `qalc` feature 接入（`App::Calculator`、启动器 tile 7、默认窗 700×640、最小 560×560、点击/悬停/键盘/UI 键/绘制适配器）；新增 `tests_qalc.rs`；基线/门禁/SBOM/CI 登记；r28 live ISO/QEMU 实拍。旧 `crates/aui-calc` 保留给 `aui-host` 兼容，不再由桌面依赖；无新 syscall、无新 `unsafe`、不改内核调度/内存/中断语义。
- 边界：本轮是**会话内计算器**（表达式实时预览、历史、科学函数、进制/分数、RAD-DEG、STO），状态不持久化、不读真实 RTC、无货币/单位/符号求解/复杂 CAS；插拔是编译期独立文件夹 + `qalc` feature，不是运行期热插拔。

## 背景

- 参考仓库：`H:\aurora-os\.scratch\qalculate-ref`（只读浅克隆 `Qalculate/qalculate-gtk`）；沿用其核心交互范式：顶部工具栏模式胶囊（RAD/DEG、DEC/HEX/BIN/OCT、a/b 分数、历史）、上方表达式输入与结果区、历史列表、左侧科学键盘 + 右侧数字键盘、实时预览与错误提示。
- 旧桌面计算器 `aui-calc` 只有 4×4 数字键盘与 `i64` 四则运算；本轮把计算器做成独立可删除文件夹并与软件中心 `aui-store`、日历 `aui-calendar` 保持同一工程边界。

## 决策

### 1. 独立 crate `crates/aui-qalc`

- `Cargo.toml` 仅依赖 `aui-core`，workspace lints；`lib.rs` 顶部 `#![cfg_attr(not(test), no_std)]`、`#![forbid(unsafe_code)]`、`#![allow(missing_docs)]`；目录 `src/{lib.rs,ui.rs,tests.rs,ui/tests.rs}` 可整体删除。
- 引擎（`lib.rs`）：`Qalc` 固定容量状态机（`expr`、`result`、`status`、`error`、`ans`/`x`、`angle`、`base`、`style`、24 条历史、按键高亮）；递归下降解析器支持 `+ - * / ^`、括号、一元正负、隐式乘法、百分号、阶乘、`mod`、`STO`、历史回调；手写数学函数（sin/cos/tan、asin/acos/atan、sqrt、ln/log/exp、abs 等）与常量 `pi/e`；进制（DEC/HEX/BIN/OCT 与 `0x/0b/0o` 字面量）、分数（`a/b`）、RAD-DEG、`e` 科学计数、`~` 近似前缀；`evaluate/fmt_result/format_value` 公开 API；`click/hover_rect/control_rect/handle_ui_key/key` 统一交互入口。
- UI（`ui.rs`）：`CalcDraw` trait 解耦像素后端；`Palette` 颜色 token；`Layout`（PAD 14、工具栏 28、表达式 44、状态 20、结果 64、历史 94/4 行、`KEY_GAP=5`、左右键盘块固定间隙 `BLOCK_GAP=10`）；Qalculate 风格绘制工具栏胶囊 + 历史按钮、占位提示（右移 8px 避免光标压首字）、状态行、右对齐结果、历史面板、左 5×5 科学键盘 + 右 4×5 数字键盘共 45 键，单字符 scale2 / 多字符 scale1，悬停/警告/主色映射；所有控件区域经裁剪与可点击登记回传桌面。
- 浮点与 nofloat：`aui-qalc` 在 `x86_64-unknown-none` 下 `f64` 编译为 soft-float 调用（`__adddf3/__divdf3/__ltdf2` 等整数例程），`llvm-objdump` 确认无 xmm/ymm 指令；桌面内核 `check-nofloat-exempt` 逐函数 3599 个、浮点/向量命中 4、豁免 1 条、bad 0，未新增 nofloat 豁免。

### 2. AUI 桌面接入

- `crates/aui-desktop/Cargo.toml`：`default = ["store", "calendar", "qalc"]`，`qalc = ["dep:aui-qalc"]`，optional 依赖，移除对 `aui-calc` 的依赖。
- `lib.rs`：`App::Calculator` 与启动器 tile 7 在开启 feature 时打开（关闭时 `launcher_app(7) == None`）；默认窗口 `rect(290, 40, 700, 640)`、最小 `(560, 560)`；`Desktop::calc` 类型为 `aui_qalc::Qalc`；`hover_rect_at` 走 `Qalc::hover_rect`；`on_key` 在焦点为计算器时把 Esc 与普通键交给 `Qalc::key`；`on_ui_key` 转发方向键/历史回溯；`calc_app_click` 转发 `Qalc::click` 并在变化时返回 `content_rect(App::Calculator)`；删除旧 16 键几何与 `calc_apply/calc_key_msg/calc_key_msg_index`。
- `paint.rs`：新增 `qalc_palette`/`qalc_fill`/`qalc_fill_round`/`qalc_text`/`qalc_intersect`/`QalcCanvas`（实现 `CalcDraw`，处理裁剪、左中右对齐文字、圆角填充描边与点击区登记）与 `paint_calculator`；关闭 feature 时 `paint_calculator` 退化为纯底色；移除只被旧计算器使用的 `fmt_i64`。
- feature 组合 `cargo check -p aui-desktop`（默认）、`--no-default-features`、`--features qalc` 均 EXIT 0（`build/qalc-nodefault-check.log`、`build/qalc-only-check.log`）。

### 3. 测试

- `crates/aui-qalc` 30 条宿主测试：引擎 18 条（四则/优先级/括号/隐式乘法/科学函数/常量/进制/分数/RAD-DEG/百分号/阶乘/mod/STO/历史/错误/零幂域）+ UI 记录式 UI 测试 12 条（45 键与面板不越界、最小/宽窗口、点击键与历史行、模式胶囊切换、错误/近似/悬停像素、文本不越矩形、命中区覆盖）。
- `crates/aui-desktop/src/tests_qalc.rs` 6 条接入测试：启动器 tile 7 与窗口几何/像素；鼠标 7×8=56 与历史；`sqrt(32)` 实时预览与提交；DEG + a/b 分数 0.75→3/4；悬停按键/历史行与点击历史回填；除零错误态与历史保留；含 `AURORA_QALC_DUMP_DIR` 整屏 PPM 导出。
- `tests.rs` 同步：删除旧 16 键 `CALC_KEYS` 导入、旧 `calculator_click_keys_keys_and_error` 测试；默认窗几何与启动器 tile 7 的 feature 断言。

## 验证

- 隔离提交树（HEAD `bfc3b20` + 本轮提交，不含并行未提交的编辑器/终端主题改动）：`cargo test -p aui-qalc -p aui-desktop` → **aui-qalc 30 passed / 0 failed**、**aui-desktop 208 passed / 0 failed**（`build/qalc-ext-test-1.log`）；共享脏工作树同期 `cargo test -p aui-desktop` 为 211 passed（含并行 3 条主题测试，`build/qalc-desktop-test-5.log`）。
- 裸机目标：`cargo build -p aui-qalc --target x86_64-unknown-none` 成功（`build/qalc-bare-build.log`）。
- 基线：`tools/gen_baseline_snapshot.py` 的 `PACKAGES` 加 `aui-qalc`；`.github/workflows/s1.yml` 宿主测试与 Miri 行加 `-p aui-qalc`；`docs/BASELINE.md` host_tests 更新为 **1636**、包数 32；`--write/--check` → `tests=1636 fuzz=6 checks=56`（`build/qalc-baseline-3.log`、`build/qalc-ext-baseline-check.log`）。
- SBOM：`docs/release/sbom.json` 重生成（workspace 48→49、external 48 不变、`aui-qalc` 入选，保留既有 kernel/image 摘要字段），`sbom.spdx.json`/`sbom.cdx.json` 重生成（`build/qalc-sbom-1.log`）。
- 门禁：隔离提交树（外部 detached worktree，不含并行未提交改动）`python tools/aurora.py check` → **56/56 ok / 0 fail、退出 0**（`build/qalc-check-ext-1.log`）；其中 `check-crates`/`check-sbom`/`check-sbom-formats`/`check-baseline-packages`/`check-doc-numbers`/`check-kernel-build`/`check-nofloat`/`check-nofloat-exempt` 全绿。
- 变异证红（临时改后逐字节还原，均 EXIT 101）：
  - M1 `starts_primary` 的 `Tok::Num(_) | Tok::LParen => false`：29 passed / 1 failed（`qalc_precedence_parentheses_unary_and_implicit_mul`，`build/qalc-mut-m1.log`）。
  - M2 `fmt_result` Hex 前缀 `b'x'→b'X'`：27 passed / 3 failed（进制与模式胶囊用例，`build/qalc-mut-m2.log`）。
  - M3 `ui.rs BLOCK_GAP 10→0` 首轮存活（断言用常量自身，等价断言），已补强绝对断言 `right.origin.x - right(left) == 10`；再变异 29 passed / 1 failed（`qalc_layout_puts_all_keys_and_panels_inside_content`，`build/qalc-mut-m3c.log`）；还原后 30 passed（`build/qalc-test-7.log`）。
- 宿主实拍（1280×800，`.scratch/qalc-shots/qalc-{initial,history,history-selected,fraction,hover,error}.png`）覆盖初始态、历史、历史回填、分数、悬停与除零错误。

## r28 ISO 实拍（QEMU/OVMF）

- 构建：`python tools/aurora.py image --features live-iso,desktop-ui` → EXIT 0（`build/qalc-image-1.log`），内核 ELF **53,033,024 B**，sha256 `8910d0b313d6c0f21d970bec61d6d133ac37ad050d8ca004e5fc51aa01c5d125`；固定到 `build/aurora-repack-kernel.bin`，用 `.scratch/make_iso_pycdlib_r28.py`（复用 r27 ISO 结构）生成 `build/release/Aurora-OS-beta-20261227-qalc-r28.iso` **56,682,496 B**，sha256 `6E625DA8326C11125EFC7A16A55F549A412BDF47ED9E384DD49FEDB481768427`。
- 运行：`.scratch/qmp868_local.py`（q35 / 1G / 1 vCPU / OVMF，QMP 4628、VNC 5998）→ `READY True`，串口 `desktop-ui: ready`，无 PANIC/exception（`build/qalc-qemu-868.log`、`build/serial-868.log`）。
- 实拍证据（`.scratch/iso868-*.png`，逐张目检）：
  - `iso868-boot-desktop.png`、`iso868-launcher-calc-tile.png`：桌面启动与启动器第 8 项「计算器」。
  - `iso868-calc-initial.png`：Qalculate 布局初始态（工具栏 RAD/DEC/a/b 胶囊、占位提示、结果 0、空历史、45 键）。
  - `iso868-calc-mul.png`：鼠标 7 × 8 = → 结果 56、历史 1 条、表达式 `7*8`。
  - `iso868-calc-sqrt-preview.png` / `iso868-calc-sqrt-history.png`：`sqrt(32)` 实时预览 `~ 5.656854249`，按 = 后历史 2 条。
  - `iso868-calc-deg-fraction.png`：DEG + a/b 胶囊，0.75 → `3/4`，历史 3 条。
  - `iso868-calc-history-recall.png`：点击历史第二行恢复 `sqrt(32)` 并实时预览，悬停高亮与手形指针。
  - `iso868-calc-hover.png`：指针悬停 `log` 键，高亮与手形指针。
  - `iso868-calc-error.png`：1 ÷ 0 → 错误「除数不能为零」警告色，历史 3 行保留。
- 输入说明：QEMU TCG 下并行/内核串口大量 AHCI 取证日志造成输入延迟，鼠标移动后需约 0.8 s 再点击；最终实拍全部用纯鼠标完成（坐标换算见 ADR-865 同源脚本）。

## 未验证与边界

- 计算器状态只在内存中：不落盘、不持久化、重启回到空表达式/空历史；不支持货币、单位换算、符号求解、函数绘图、复数/矩阵与复杂 CAS。
- 本轮未跑完整 `aurora.py test` 判定表、Miri、fuzz 与真机；ISO 实拍为 QEMU/OVMF TCG，不是真机。
- `crates/aui-calc` 保留给 `aui-host` 兼容，本轮未删除；桌面不再依赖它。
- AOCI 索引未更新（AOCI MCP 在本会话不可用）。
- 编号说明：并行会话已占用 ADR-818 起若干编号与 ADR-867（阶段 B 第六片），本轮取 **ADR-868**。