# ADR-806：AUI 任务栏矢量图标与对称箭头光标

状态：已采纳（2026-12-23；用户圈选任务栏“中 / Wi-Fi / 音量 / 电池 / 滑杆”图标要求继续优化，并要求鼠标改成对称箭头；`aui-desktop` **45 passed**、clippy 零告警、`aurora.py check` **57/57 ok**，内核与桌面 ISO 重建，OVMF/KVM QMP 9 张截图复验；未改 syscall ABI、锁序、`mm`/`sched`/`trap`，未引入新依赖/堆/`unsafe`/浮点）

- 范围：修改 `crates/aui-desktop/src/paint.rs`、`crates/aui-desktop/src/lib.rs`；文档 `docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`
- 关联：ADR-801（SDF 图标/软阴影）、ADR-803（Fluent 2 视觉）、ADR-804（比例 UI 字体）、ADR-805（圆角/圆形解析 AA 与头像）

## 背景

ADR-805 处理了圆角/圆形与头像后，任务栏系统托盘仍由几个旧图元组成，小尺寸下观感不佳：

- **“中”输入法指示**：用 14px 4-bit 点阵文字绘制，笔画偏细且带位图台阶，与旁边的矢量图标不统一；
- **Wi-Fi**：只有两段折线近似弧（半径 6/11、线宽 1.5px），在小尺寸下挤成一块，缺乏圆弧解析 AA；
- **音量**：空心扬声器折线 + 两段折线弧，小尺寸下轮廓零碎；
- **电池**：外壳描边 + 内条比例偏小（约 60%），终端帽与外壳衔接生硬；
- **滑杆（控制中心）**：轨道上的圆点半径只有约 1.6px，几乎看不出是旋钮；
- **鼠标光标**：旧版是右倾非对称箭头（`cursor_run` 每行从左向右扩张），用户要求改为对称箭头；且旧 `cursor_rect` 只覆盖 14×21，需要与新形状对齐。

## 决策

1. **解析弧段与凸多边形填充**（`paint.rs`）：
   - 新增 `Pen::arc_sector`：以半径带 SDF（`cov8(abs(dist-r8)-half8)`）乘角度楔形覆盖率（径向边界 `cov8(ang8)`）解析绘制扇形弧，支持上/下/右三个方向；`arc_upper`/`arc_lower`/`arc_right` 改为调用它，替换原 24 段折线 + 圆头 `line_g`；同时惠及 Globe、Bell、Undo/Redo。
   - 新增 `Pen::convex`：4×4 子采样 + 顶点同侧判定填充凸多边形（最多 8 顶点），带 AA 覆盖率，用于实心扬声器。
   - 删除已无调用者的 `fp_x4`/`fp_y4`。
2. **托盘图标重绘**：
   - `Icon::Wifi`：中心圆点 (12,19) + 三段解析弧半径 5/9/13、span 80，弧间留出清晰空隙；
   - `Icon::Volume`：实心凸多边形扬声器 `(2,9)-(6,9)-(12,4)-(12,20)-(6,15)-(2,15)` + 两圈解析声波（r=5/9，span 68）；
   - `Icon::Battery`：圆角外壳描边 (2,7,17,10,r2) + 圆角终端帽 (19,10,2,4,r1) + 圆角电量条 (4,9,12,6,r1)（约 82% 视觉比例）；
   - `Icon::Sliders`：两条轨道 + 旋钮半径 3（18px 下约 4.5px 直径），线/旋钮层次清晰；
   - 新增 `draw_ime_glyph`：在 17×17 笔盒内用 `Pen` 画圆角“口”框 (5,7,14,10,r2) 与居中竖画 (12,3)-(12,21)，替代 `draw_text_center("中")`。
3. **对称箭头光标**：
   - 删除 `cursor_run` 与旧右倾填充；新增 `cursor_inside(rx, ry, outer)`（1/16 像素定点）描述“等腰三角形箭头 + 圆角竖柄”的内外轮廓，外轮廓比内轮廓宽约 1.5px 形成黑色描边；
   - `draw_cursor` 在 x±10、y..y+22 范围内做 8×8 子采样覆盖率，先以 `cov_outer` 混黑色 `C_BG0`，再以 `cov_white = white/outer` 混白色 `C_WHITE`，得到无锯齿且关于热点 x 严格镜像的对称箭头；热点仍在尖端中心；
   - `Desktop::cursor_rect` 同步改为 `x-10..x+10`、`y..y+22`，避免指针移动时的局部脏区漏掉新光标像素。
4. **测试**（`paint::tests`）：
   - 新增 `cursor_is_symmetric_antialiased_and_has_white_core`：逐行镜像断言（旧右倾箭头会失败）、白芯/AA 中间色计数，并附单侧右倾负样本；
   - 新增 `wifi_icon_arc_sectors_are_symmetric_with_aa`：24×24 下逐像素左右镜像、AA 中间色数量、圆点与弧间空隙；
   - `partial_dirty_redraw_matches_full_render_after_interactions` 在第 0 步（指针移动到 200,120）证红，暴露 `cursor_rect` 仍按旧 14×21 口径；同步改为 x±10、y..y+22 后转绿。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-desktop` **45 passed / 0 failed**（43→45）；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零告警；`cargo fmt -p aui-desktop` 已执行。
- **基线 / 静态门禁**：`docs/BASELINE.md` host_tests 1319→**1321**，`gen_baseline_snapshot.py --write` 重生 `docs/baseline-snapshot.json`（`tests=1321 fuzz=6 checks=57`）；`aurora.py check` **57/57 ok、0 FAIL**（`.scratch/check806.log`）。
- **内核与镜像**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，ELF **43,466,184 B** sha256 `5c7999033f995264d95df8056b13eb409de791baa0d2f68d32c8c5420d5c79e7`；`xorriso` 打包 `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` **47,429,632 B** sha256 `1935d7d02b473bb8c71dd03a3154ee9390d7fa3b037f5b3ab19ab1a76731e595`（覆盖同路径 ADR-805 旧版）。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`.scratch/qmp803_desk.py` + `.scratch/run803_interact.py`）：`READY 3.203 s`，四条串口锚点齐全，无 panic；9 张 `.scratch/desk803-01..09.png` 覆盖更新。
  - `.scratch/tray_qemu805b.png`（QEMU 实机 6× 裁剪）：矢量“中”、三段 Wi-Fi、实心扬声器+双声波、圆角电池/约 82% 电量条、双滑杆旋钮清晰可辨；
  - `.scratch/cursor_qemu805b.png`（QEMU 实机 10× 裁剪）：桌面中央指针为左右镜像的对称箭头，白芯 + 黑描边 + 边缘 AA，无旧右倾尾巴。

## 产物

- 新增：`docs/adr/ADR-806-AUI任务栏矢量图标与对称箭头光标.md`、`.scratch/check806.log`、`.scratch/tray_qemu805b.png`、`.scratch/cursor_qemu805b.png`。
- 修改：`crates/aui-desktop/src/paint.rs`、`crates/aui-desktop/src/lib.rs`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`、`build/release/Aurora-OS-beta-20261223-desktop-ui.iso`；QMP 截图 `.scratch/desk803-01..09.png`。

## 未做 / 诚实边界

- 仍是 1280×800 @1× CPU 整数光栅、无 GPU/合成器；图标为自研 SDF/子采样矢量，不是 Fluent 图标字体逐像素复刻；光标为自研对称箭头，不是 Windows 光标主题文件。
- 本轮只重绘用户圈选的托盘图标（中、Wi-Fi、音量、电池、滑杆）与光标；其他图标只随 `arc_sector` 解析弧实现间接受益，未逐个重画。
- 6×/10× 裁剪来自 QEMU/OVMF/KVM 1280×800 稳定态截图；默认档 ktests、全量 QEMU 判定矩阵、Miri/CI、VMware、真机 M7（0/51）、ISO 签名均未复跑；AOCI 索引未更新（本会话 MCP 不可用）。