# ADR-805：AUI 圆角/圆形解析抗锯齿与图标头像精修

状态：已采纳（2026-12-23；用户反馈“图标和窗口圆角还存在锯齿化，如导航栏图标、头像”，在 ADR-801/803 的抗锯齿基础上继续处理圆角内侧、圆形与细线图标；`aui-desktop` **43 passed**、`aui-render` **61 passed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**，`live-iso,desktop-ui` 内核与桌面 ISO 重建，OVMF/KVM QMP 9 张截图复验；未改 syscall ABI、锁序、`mm`/`sched`/`trap`，未引入新依赖/堆/`unsafe`/浮点）

- 范围：修改 `crates/aui-desktop/src/paint.rs`、`crates/aui-desktop/src/tests.rs`（随 `cargo fmt -p aui-desktop` 同步格式化的 `lib.rs`、`apps/files.rs`、`apps/monitor.rs` 无逻辑变化）；文档 `docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`
- 关联：ADR-796（桌面接线）、ADR-797（动效）、ADR-799（host-ui 重写）、ADR-800（Files/Monitor）、ADR-801（SDF 图标与软阴影）、ADR-802（背景模糊与放大文字 AA）、ADR-803（Fluent 2 视觉与四角 AA）、ADR-804（比例 UI 字体）

## 背景

ADR-803 只对顶层窗口/面板/菜单的四角做了 `capture_corners` + `aa_round_corners` 后处理，仍有三类明显锯齿：

1. **圆角内侧与控件圆角**：`fill_round`/`blend_round`/`stroke_round`/`fill_circle` 仍使用整数 `row_span` 硬行跨度；`RoundClip` 也按硬行裁剪窗口内容。窗口外轮廓的 8×8 角块虽被后处理平滑，但圆角内侧内容裁剪、侧栏选中条、按钮/卡片/头像等圆角仍是阶梯边缘。
2. **头像**：任务栏与启动器底部用硬边 `fill_circle` + 点阵 `draw_text("X")`，圆形轮廓有明显台阶，字母 X 是 4bit 位图点阵。
3. **小尺寸线性图标**：导航栏 back/forward/up、侧栏、托盘与 Dock 的 24×24 SDF 图标在 1× 下 `vt=1` 描边半径只有 1px 源像素，线太细、细碎像素感强，且线段端点投影整数除法的截断误差让斜线偏细、不对称。

## 决策

1. **解析 SDF 圆角/圆形覆盖率抗锯齿**（`paint.rs`）：
   - 新增 `norm_rad(r, rad)` 归一化半径，新增 `RoundSdf`（`x0q/y0q/x1q/y1q/radq` 四倍定点）与 `cov(x,y)` 逐像素覆盖率；
   - 新增 `paint_cov_px`、`paint_round_row`、`paint_ring_range`：逐行整段填充内部，只对边界像素按 `cov` 混合，避免整块逐像素开销；
   - `fill_round` / `blend_round` 统一改走 `paint_round_row`（圆角矩形解析 AA）；
   - `stroke_round` 改为外/内双 SDF 的环覆盖率 AA，保留内部不重复覆盖；
   - `fill_circle` 改为圆 SDF 覆盖率 AA；
   - `glass_panel_ex` 顶部提亮渐变改走 `paint_round_row`，不再硬行截断。
2. **`RoundClip` 解析 AA 裁剪**：新增 `paint_pixel` / `paint_span`，窗口圆角内裁剪到内容边缘时，按 SDF 覆盖率把部分覆盖像素混合到窗口底色 `C_BG2`，不再用整数行硬切。
3. **移除过时四角后处理**：删除 `capture_corners` / `aa_round_corners` / `CornerBg` / `corner_origins` / `mix_cov` 以及窗口、Dock、启动器、控制中心、右键菜单中的调用——逐像素解析 AA 已覆盖，且旧后处理会覆盖真实背景模糊/软阴影并在角部留下缺口。
4. **小尺寸图标描边加实**：`Pen::stroke_r4` 提高最小描边半径——`vt=1` 至少 `radius=3`（1.5px）、`vt>=2` 至少 `radius=4`（2px）；修正 `line_g` 线段投影整数除法为四舍五入，提升对称性。
5. **矢量头像**：新增 `draw_avatar(t, cx, cy, r, accent: u8)`——AA 圆底 + `Pen` 矢量“X”首字母；任务栏 `r=9`、启动器底部 `r=14` 全部替换原 `fill_circle` + 点阵文字。
6. **测试与证红**：
   - 重写 `round_corner_aa_blends_partial_coverage_and_skips_full_ones` → `fill_round_has_analytic_corner_aa_with_hard_negative`（含硬边负样本）；
   - 新增 `fill_circle_and_avatar_have_antialiased_edge` 与 `stroke_round_ring_is_antialiased_and_keeps_interior`，均带旧硬边负样本；
   - `aui-desktop` 41→**43 passed**。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-desktop` **43 passed / 0 failed**；`cargo test -p aui-render` **61 passed / 0 failed**；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零告警（`aui-text` 3 条、`aui-calc` 1 条既有依赖告警保留）；`cargo fmt -p aui-desktop` 已执行。
- **基线 / 静态门禁**：`docs/BASELINE.md` host_tests 1317→**1319**，`gen_baseline_snapshot.py --write` 重生 `docs/baseline-snapshot.json`（`tests=1319 fuzz=6 checks=57`）；`PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python3 tools/aurora.py check` **57/57 ok、0 FAIL**（`.scratch/check805.log`）。
- **内核与镜像**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，ELF **43,424,568 B** sha256 `5ec38447e6efd75d67d634444c5d4ea23afa184bf1d84e05527fd5234ad72fa0`；`xorriso` 打包 `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` **47,388,672 B** sha256 `c24b9ccfc21cc449b6dfa9b045ccfd9f93a7dc11019370a4187472d7952303dd`（覆盖同路径 ADR-804 旧版）。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`-vnc :97`，脚本 `.scratch/qmp803_desk.py` + `.scratch/run803_interact.py`，9 张 `.scratch/desk803-01..09.png` 覆盖更新）：
  - `READY 3.403 s`，四条串口锚点齐全，无 panic / 无 desktop-ui 错误行。
  - 6× 最近邻裁剪（`.scratch/crop_avatar2.png`、`crop_nav2.png`、`crop_sidebar2.png`、`crop_tray2.png`、`crop_win_corner2.png`、`crop_dock2.png`）：头像圆边平滑、X 为清晰矢量笔画；导航栏/托盘图标线条更实且保留 AA；窗口左上角弧线连续平滑，无旧缺口/硬夹边；启动器、Settings、右键 Acrylic 面板圆角与背景模糊保持正常。
  - 9 张交互覆盖：默认桌面、桌面图标悬停、Dock 文件预览卡、启动器 18 磁贴、Settings、关闭按钮红色悬停、关闭无残影、右键菜单悬停、Esc 关闭无残留。

## 产物

- 新增：`docs/adr/ADR-805-AUI圆角圆形解析抗锯齿与图标头像精修.md`、`.scratch/check805.log`。
- 修改：`crates/aui-desktop/src/paint.rs`、`crates/aui-desktop/src/tests.rs`（及随 `cargo fmt` 格式化的 `lib.rs`、`apps/files.rs`、`apps/monitor.rs`）、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`、`build/release/Aurora-OS-beta-20261223-desktop-ui.iso`；QMP 截图 `.scratch/desk803-01..09.png` 与 6× 裁剪 `crop_*2.png`。

## 未做 / 诚实边界

- 仍是 1280×800 @1× CPU 整数光栅、无 GPU/合成器，不宣称与 Windows 11 逐像素等价。
- 文字仍为 ADR-804 的 14px 4-bit 灰度比例位图（无 FreeType/ClearType）；图标与头像为自研 SDF 矢量，不依赖 SVG 渲染器。
- 仅覆盖导航/侧栏/托盘/Dock 等 24×24 图标与两处头像；未做窗口缩放动画、多桌面、通知中心、输入法、无障碍。
- **启动环境**：新 ISO 在 OVMF/UEFI + KVM 下约 3.4–3.6 s 进入桌面；不带 OVMF 的 SeaBIOS（传统 BIOS）路径会在内核 `bootstrap_va_res` 报 `OutOfMemory`（`qemu-exit=37`），与用户截图的 Limine `Loading executable 'boot():/boot/aurora.bin'...` 文本页现象不同。用户实际使用的虚拟机/固件是否开启 UEFI 尚未确认，Legacy BIOS 兼容未实现。
- 仅验证 QEMU/OVMF/KVM 1280×800 稳定态 9 张截图与宿主测试；默认档 ktests、全量 QEMU 判定矩阵、Miri/CI、VMware、真机 M7（0/51）、ISO 签名均未复跑/未验证；AOCI 索引未更新（本会话 MCP 不可用）。