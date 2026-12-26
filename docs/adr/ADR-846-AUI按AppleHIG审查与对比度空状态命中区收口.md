# ADR-846：AUI 按 apple-design（Apple HIG）审查与对比度 / 空状态 / 命中区收口

状态：已采纳（2026-12-25；用户要求安装 `https://github.com/dickwu/apple-design-skill.git` 并用该 skill 优化 UI；本片按 Apple HIG 审查 AUI 深色主题、编辑器浅色主题、监视器空状态与标准窗口三点命中区，并落设计审查报告；宿主 171 passed / 0 failed（当前共享树，含并行 Structure 拖动修复）、4 组变异证红、`check` 56/56、基线 `tests=1496`、Aurora r12 ISO QEMU/OVMF 实拍；零新 syscall / 零新 `unsafe` / 零堆 / 无浮点）

- 范围：`docs/design/AUI设计审查-AppleHIG.md`、`crates/aui-desktop/src/lib.rs`、`crates/aui-desktop/src/paint.rs`、`crates/aui-desktop/src/paint/settings_pages.rs`、`crates/aui-desktop/src/tests.rs`、`crates/aui-desktop/src/tests_apple_ui.rs`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`
- 关联：ADR-814（编辑器 IntelliJ Light 与 TODO/Terminal 停靠区）、ADR-827（终端三点并入 tab 栏）、ADR-835（Argus 九页布局）、ADR-841（曲线平滑抗锯齿）、ADR-842/843/844（进程表卡片、侧栏对齐、统一 `C_BG2` 背景）、ADR-845（监视器右键菜单）

## 背景

用户安装 `apple-design` skill（安装目录由 `apple-design-skill` 重命名为 `apple-design`）并要求用它优化 `H:\aurora-os` 的 AUI 桌面 UI。按 skill 的 Review 流程读取 `SKILL.md`、`references/cross-platform.md` 及 11 篇 HIG 参考（`accessibility`、`layout`、`typography`、`color`、`designing-for-macos`、`dark-mode`、`windows`、`writing`、`feedback`、`context-menus` 等）后，对深色外壳、监视器九页、设置页与编辑器浅色主题做五镜头审查，确认三类可落地问题：

1. 深色主题 `T_TX3=#6B7686` 在 8 个深色表面最低仅 2.67:1（`T_BTN_HOVER`）、在 `T_BG0` 4.30:1；强调色 `#3D5AFE` 直接当小字最低 2.77:1（`T_BTN`）；强调填充配近黑字最低 3.86:1。编辑器浅色 `ED_FG_SUBTLE=#A4A9B3` 在纯白仅 2.36:1，`RUN_GREEN` 2.90:1、`COMMENT` 3.36:1、`ED_ACCENT` 4.28:1 等也不达 WCAG AA 4.5:1。
2. 监视器服务/启动/连接三个列表在 0 行时只有表头空白，没有标题与下一步提示（r11 ISO 连接页 live 0 行即如此）。
3. 标准窗口左上三点视觉 12×12、命中区也只有 12×12，低于 macOS 最小 20×20 pt 控件尺寸。

## 决策

1. **审查与报告**
   - 新增 `docs/design/AUI设计审查-AppleHIG.md`，按 skill 要求的 `Design review — <App>` → `Summary / Critical / Improvements / Craft notes / What works / Platform notes` 结构记录；引用格式为 `file.md › Heading`，Apple 原文引用每条 <15 词，所有结论附 Python WCAG 数字或 QEMU 实拍/宿主断言证据。
   - 报告结论：评审前 **Critical issues**，完成本片修复后 **Good**；保留 2 项 High（Terminal/Editor 紧凑三点仍 12×12、平台无读屏语义/完整键盘遍历/文字缩放）、3 项 Medium/Low 待办。报告明确声明这是自研 no_std Rust AUI 借 HIG 设计原则审查，不是 AppKit/SwiftUI 合规。

2. **深色主题对比度与语义强调色 token**
   - `lib.rs`：`T_TX2` `#A5B0C3 → #AEB9CC`（8 表面 6.22–10.01:1）、`T_TX3` `#6B7686 → #96A1B3`（4.71–7.59:1）；新增 `pub const fn accent_ink(accent: u8) -> u32` 返回 `[#91AAFF, #60A5FA, #F5A524, #A78BFA]`，专供深色表面上的强调色文字/图标（6 个主要表面 4.52–8.78:1）；`on_accent(accent)` 改为 `accent % 4 == 0` 返回白 `#FFFFFF`、其余返回近黑 `#0A0A0A`，专供强调色填充底上的文字/图标/选中态（`#3D5AFE` 配白 5.13:1；`#60A5FA/#F5A524/#A78BFA` 配近黑 7.79/9.70/7.27:1）；`ACCENT_DARKS[0]` `#3AA8E0 → #2F49D8`，四档深强调色配 `on_accent` 为 6.85/8.66/8.54/5.35:1。
   - `paint.rs` / `paint/settings_pages.rs`：强调色文字与图标统一改用 `accent_ink`；强调色填充底上的字/图标/选中态统一改用 `on_accent`；`C_WHITE` 仅保留在壁纸图、滑块白芯等非文字场景。
   - 测试 `tests_apple_ui.rs::dark_theme_text_and_accent_contrast_meet_wcag_aa` 对 `T_TX/T_TX2/T_TX3` × 8 表面、`accent_ink(0..4)` × 8 表面、`on_accent(0..4)` × `ACCENTS/ACCENT_DARKS` 共 8 个填充底逐一断言 ≥4.5:1。

3. **编辑器浅色主题对比度（保留 IntelliJ Light，不切回 Islands Dark）**
   - `paint.rs`：`ED_FG_MUTED=#525B68`（白 6.87）、`ED_FG_SUBTLE=#606875`（5.62）、`ED_GUTTER=#606975`（5.56）、`ED_ACCENT=#295FCE`（5.80）、`ED_RUN_GREEN=#37824C`（白 4.71）、`ED_CLI_MUTED=#888C94`；`ed_syn_color` 的 `TOK_COMMENT=#667079`（5.05）、`TOK_DOC=#4D764F`（5.22）、`TOK_ANNOTATION=#7A6800`（5.52），`ed_lang_color` 的 JavaScript=`#7A6800`、Plain=`#6A7380`（4.80）。
   - 新增 `paint::tests::editor_light_tokens_meet_wcag_aa` 守住纯白编辑岛（`ED_ISLAND`）≥4.5:1。非纯白激活底（`ED_TOOLACT`/`ED_TREESEL`）上部分 muted/comment 仍低于 4.5:1，作为 Medium 待办写入设计审查报告，不改用户指定的整体调色板。
   - 同步更新 `tests.rs` 中旧颜色与阈值断言：`on_accent`/`accent_ink` 期望、注释像素 `0x8C8C8C → rgb(0x66_70_79)`、编辑器强调蓝分割条 `rgb(0x2F_6A_E0)/rgb(0x29_5F_CE)`、Photos 未悬停箭头阈值 `<0x90 → <0xC8`（因 `T_TX3` 变亮）。

4. **监视器 0 行空状态**
   - `paint.rs` 新增 `fn paint_monitor_empty_state<T: PixelTarget>(t, area, icon, accent, title, hint)`：取列表区中心 `cx/cy`，画 48px `C_BG3` 圆底、24px `accent_ink(accent)` 图标、`C_TX` 标题、`C_TX3` 提示。
   - 服务页 `if n == 0`：`Icon::Gear`、「暂无服务」、「系统启动服务后会显示在这里」；启动页：`Icon::Power`、「暂无启动项」、「检测到启动项后会显示在这里」；连接页：`Icon::Globe`、「暂无连接」、「当前没有活动连接，建立网络连接后会显示在这里」。
   - 新增 `tests_apple_ui.rs::monitor_empty_lists_show_hig_empty_state`，按每个页签当前 `monitor_list_rect()` 取列表中心，断言强调色抗锯齿像素（`count_accent_ish`）、`C_BG3` 圆底像素、标题/提示非背景像素；测试中切页签前重新取列表矩形（连接/服务/启动为全宽列表，不能复用进程页左卡矩形）。

5. **标准窗口标题栏三点命中区**
   - `lib.rs` 新增 `WINDOW_DOT_HIT_W=20`、`WINDOW_DOT_HIT_H=24`；`caption_btn_rect` 标准窗口分支按视觉圆点中心扩展为 20×24（`cx-10`, `cy-12`），视觉圆点仍 12×12、中心不变，相邻点 20px 步长首尾相接不重叠；窗口按钮样式 1（右上三键）、Terminal/Editor 紧凑三点分支不变。
   - 新增 `tests_apple_ui.rs::window_dot_hit_area_meets_hig_minimum_without_moving_visuals`：三点命中区 ≥20×20 且中心与视觉圆点重合，并点击视觉圆点外 `+9/+11` 成功关闭文件窗口。

6. **保留的 trade-off 与未做项**
   - Terminal/Editor 的紧凑三点保持 10px 视觉/12px 命中；因点距仅 13px，扩到 20px 会重叠或必须移动圆点、改变 ADR-814/827 已确认布局，记入 High 待办。
   - 系统外壳深色、编辑器固定浅色；未做系统外观切换、Dynamic Type/文字缩放、读屏辅助功能树、键盘-only 全流程验证。
   - 右键菜单禁用项保留 Argus/Windows 的「置灰」而非 HIG 的「隐藏」，记入 Low 待办。

## 测试与变异

- 新增 4 条宿主用例（3 条在 `tests_apple_ui.rs`，1 条在 `paint.rs::tests`）：
  1. `monitor_empty_lists_show_hig_empty_state`（三页空状态图标/圆底/标题/提示）。
  2. `window_dot_hit_area_meets_hig_minimum_without_moving_visuals`（命中区尺寸/中心/外沿点击关闭）。
  3. `dark_theme_text_and_accent_contrast_meet_wcag_aa`（深色文字/强调色文字/填充底对比度全表）。
  4. `editor_light_tokens_meet_wcag_aa`（编辑器浅色小字与语法色白底对比度）。
- 4 条变异均实测证红并逐字节还原：
  - `T_TX3` 改回 `#6B7686` → `dark_theme_text_and_accent_contrast_meet_wcag_aa` 红：`文字 0xFF6B7686 on 0xFF070A11 仅 4.30:1，低于 4.5:1`。
  - 连接页 `if n == 0` 改为 `if false` → `monitor_empty_lists_show_hig_empty_state` 红：`连接空状态图标应使用强调蓝绘制: 0`。
  - `WINDOW_DOT_HIT_W/H` 20/24 改 12/12 → `window_dot_hit_area_meets_hig_minimum_without_moving_visuals` 红：`窗口圆点命中区应 ≥ 20×20: ... 12×12`。
  - `ED_ACCENT` 改回 `rgb(0x35_74_F0)` → `paint::tests::editor_light_tokens_meet_wcag_aa` 红：`ED_ACCENT on ED_ISLAND 仅 4.28:1`。
- 变异全部还原后，最终共享树重跑 `cargo test -p aui-desktop --offline`：**171 passed / 0 failed / 0 ignored**（`build/test-846-final.log`；含并行会话的 Structure 拖动用例）。

## 实测读数（2026-12-25）

- 宿主测试：`cargo test -p aui-desktop --offline` **171 passed / 0 failed / 0 ignored**（`build/test-846-final.log`）。
- 基线：`docs/BASELINE.md` host_tests **1496**（`aui-desktop=171`），`python tools/gen_baseline_snapshot.py --write` 写 `tests=1496 fuzz=6 checks=56`，`--check` 复验 `baseline ok: tests=1496 fuzz=6 checks=56`。
- 门禁：`python tools/aurora.py check` 退出 0，末段门禁全部 `[ ok ]`。
- 镜像 / ISO：`python tools/aurora.py image --features live-iso,desktop-ui` 成功，内核 ELF **49,337,672 B** sha256 `dcd1fb48e5498e20b14192e21d9eef38b39e098054d7124004fd1fec002512b8`（`build/image-846.log`），`.tools/iso838-root/boot/aurora.bin` 已覆盖为同一 sha；`.scratch/make_iso_pycdlib_r12.py` 打包 `build/release/Aurora-OS-beta-20261225-argus-monitor-r12.iso` **52,985,856 B** sha256 `9c745baa6b3a3364ea776fcfa1b7bcbff917ea9465ae811c21541243d14d6757`（`build/iso-846.log`）。r12 ELF 比 r11（51,306,160 B）小 1,968,488 B，原因未归因（本跑命令环境含 `CARGO_INCREMENTAL=0`，但未做对照实验）；r12 内核实拍确认新界面生效。
- QEMU/OVMF 实拍（TCG `-smp 1`、1280×800，`.scratch/qmp846_local.py apple_ui`）：`READY True`，串口含 `desktop-ui: ready` 与 `hist_loaded=11 hist_len=12 writable=true persisted=true day=12`，`PANIC=False`，无残留占用 4607 端口的 qemu 进程（`build/qmp846-r12-all.log`、`build/serial-846.log`）。截图：`iso846-boot-desktop.png`（桌面/文件管理器窗口三点）、`iso846-mon-procs.png`（监视器进程页与右侧本机配置）、`iso846-mon-conns-empty.png`（连接页 live 0 行空状态：地球图标 + 暂无连接 + 提示）、`iso846-settings.png`（设置总览与侧栏）、`iso846-editor-light.png`（IntelliJ Light 编辑器/终端/项目树）、`iso846-monitor-closed-by-hit.png`（点击监视器视觉圆点外、20×24 命中区内的 `(137,90)` 后监视器关闭，露出后面的编辑器）。
- 未在 QEMU 实拍：服务/启动页空状态（live 盘有 4 项服务、5 项启动项；空状态由新增宿主用例注入 0 行快照覆盖），窄窗口/高 DPI/系统外观切换/键盘-only/读屏未验证。

## 边界

- 仅改 `aui-desktop` 的 token、绘制、命中区、测试与设计/ADR 文档：无新 syscall、无新 `unsafe`、无锁序改动、无浮点、无堆分配、不改 `MonitorState` 与内核调度语义。
- 共享工作区含并行会话改动（编辑器 Structure 拖动修复等），本轮未触碰其源码；最终全量 171 与基线 1496 是共享树读数，含该并行用例。
- 全量判定矩阵、Miri、fuzz、真机 M7 未重跑；`Terminal/Editor` 紧凑三点命中区、文字缩放、读屏/键盘遍历、非纯白编辑器底对比度与右键禁用项策略留作后续 ADR。
- AOCI 索引未更新（AOCI MCP 本会话不可用）；共享工作区未提交；ISO、日志、截图在 `build/` 与 `.scratch/` 下不入库。