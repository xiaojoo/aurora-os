# ADR-802：AUI 玻璃面板真实背景模糊与放大文字抗锯齿

状态：已采纳（2026-12-23；用户明确裁决“视觉效果超过 host-ui 这个设计真值源，按主流优化，不用对齐”；`aui-desktop` 宿主测试 **40 passed / 0 failed**、`aui-render` **61 passed / 0 failed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**，`live-iso,desktop-ui` 内核与桌面 ISO 重建，OVMF/KVM QMP 8 张截图复验；未改 syscall ABI、锁序、`mm`/`sched`/`trap`，未引入新依赖/堆/`unsafe`）

- 范围：修改 `crates/aui-core/src/lib.rs`、`crates/aui-render/src/lib.rs`、`crates/aui-desktop/src/{paint.rs,lib.rs,tests.rs}`、`kernel/src/main.rs`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`、`docs/adr/ADR-802-*.md`、`docs/adr/INDEX.md`、`BACKLOG.md`
- 关联：ADR-796（desktop-ui）、ADR-797（脏区/栈/悬停）、ADR-799（8 位 alpha 与 host-ui 重写）、ADR-800（Files/Monitor）、ADR-801（图标 AA + 解析软阴影）；本轮起视觉观感不再以 `crates/host-ui` 为上限

## 背景

ADR-801 交付后仍有两处明显低于主流桌面 GUI 观感：

- 玻璃面板（Widgets/Dock/启动器/控制中心/右键菜单）只有半透明纯色叠加，没有真实背景模糊，面板下内容清晰可见，缺少磨砂玻璃质感。`host-ui` 的 Slint `GlassPanel` 同样只有纯色 + 外部投影，因此本轮按用户裁决不再受“对齐 host-ui”约束，按主流桌面毛玻璃实现。
- 另一 agent 在未提交工作区为 `scale > 1` 文字新增 `draw_text_scaled_aa` 定点双线性采样，但左/顶边缘钳制索引后仍保留小数权重，导致最左列鬼影，并留下 `manual_clamp` clippy 告警与零像素级测试。

## 决策

1. **像素读回契约（`aui-core`）**：
   - `PixelTarget` 新增带默认实现 `fn read_pixel(&self, x, y) -> Option<u32>`，只保证返回规范化 `0xFFRRGGBB` 低 24 位 RGB；不支持读回的目标返回 `None`，背景模糊静默退回旧半透明混合，不破坏既有自定义目标与测试假目标。
   - `CountingTarget`/`ClipTarget`/`TranslateTarget`/`RoundClip` 转发（裁剪/平移包装器按自身语义限制读回范围）；`MemoryTarget` 直接读缓冲并规范化；内核 `FrameTarget` 通过 `Frame::get` 读回 back buffer，按 `Frame::masks()` 解包到 RGB。
2. **真实玻璃背景模糊（`aui-desktop`）**：
   - 新增 `blur_backdrop(t, r, corner)`：2 趟分隔式盒式模糊（每趟横+纵），半径 12px，整数定点滚动窗口求和，近似高斯；无浮点、零堆、零 unsafe，栈上仅 32 槽环形 pending 数组。
   - 就地流式计算：每行/每列延迟写出 `x-rad`/`y-rad` 并先读后写，避免覆盖仍被滑窗使用的源像素；圆角蒙版内写回（`row_span` 与玻璃底板同形），圆角外与面板外不污染。
   - `glass_panel_ex` 顺序改为先 `blur_backdrop`，再 `soft_shadow`，再玻璃底/顶部渐变/高光描边；覆盖 Widgets 3 卡、Dock、启动器、控制中心、右键菜单全部玻璃面板。
3. **部分脏矩形与模糊的一致性（关键正确性）**：
   - 背景模糊回读目标像素；如果脏矩形只覆盖面板一小条，条内为新底图、条外仍是上一帧玻璃，模糊窗口会读到旧玻璃形成反馈鬼影/接缝。
   - `render` 开头对裁剪做 `expand_glass_clip`：对与裁剪包围盒相交的完整玻璃面板做不动点并集扩张（含各弹层当前 y 平移），再与屏幕求交；固定图层顺序随即将整块面板底图重画，再模糊。因重画规则确定，扩张后的面板外像素与整帧渲染逐像素一致。
   - 新增 `expand_glass_clip` 迭代不动点：小屏下 widget 第三块会跨进 Dock，必须把 Dock 也扩进裁剪，否则 Dock 模糊被跳过导致部分重绘与全屏不一致（宿主压力测试首轮 `(256,284)` 单通道差 1 即由此抓到）。
4. **放大文字抗锯齿修复**：
   - `draw_text_scaled_aa` 对源坐标 `sx0_raw/sy0_raw` 与其 `+1` 分别钳制到 `[0, w-1]`/`[0, 15]`；负坐标/越界时两个采样点落在同一边缘像素，消除旧逻辑“钳索引但保留小数权重”的最左/最顶鬼影列行。
   - `scale == 1` 原 4bit alpha 扫描线路径与 `scale == 0` 提前返回保持零回归。
5. **测试与质量**：
   - 新增 `scaled_text_bilinear_has_no_edge_ghost_and_keeps_gradient`：用第 0 列全透明、第 1 列有笔画的 `'!'` 在 `scale=2` 渲染，断言最左目标列保持背景色、存在灰度 AA 像素且峰值覆盖率 >200（旧边缘逻辑会在最左列染出鬼影）。
   - 新增 `glass_backdrop_blur_smooths_sharp_boundary_and_respects_rounding`：红/蓝硬边界在圆角面板内被混成中间色，面板外与圆角外像素不变，内部左右色调保持。
   - 既有 `partial_dirty_redraw_matches_full_render_after_interactions` 继续覆盖“脏区重绘 == 全屏重绘”，在真实模糊接入后成为裁剪扩张与圆角蒙版的回归闸门。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-desktop` **40 passed / 0 failed**（38→40）；`cargo test -p aui-render` **61 passed / 0 failed**；`aui-desktop` clippy 零告警（`aui-text` 3 条、`aui-calc` 1 条既有依赖告警未动）。
- **开发中由测试证红并修复的真实缺陷**：
  - 边缘采样权重 bug：`sx0/sy0` 钳制后仍保留 `rem_euclid` 权重并采样下一列/行，`scale=2` 最左/最顶像素得到约 75% 下一列权重；修正为两采样点独立钳制。
  - 部分重绘不一致：`partial_dirty_redraw_matches_full_render_after_interactions` 首轮在 `(256,284)` 报 `0xff696e78` vs `0xff696f78`，根因是扩张 Widgets 后的裁剪只覆盖 Dock 顶部一条，Dock 模糊被跳过；改为玻璃面板不动点扩张后通过。
- **基线 / 静态门禁**：`docs/BASELINE.md` host_tests 1311→**1313**，`gen_baseline_snapshot.py --write` 重生 `docs/baseline-snapshot.json`（tests=1313、checks=57）；`PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python3 tools/aurora.py check` **57/57 ok、0 FAIL**（`.scratch/check802.log`）。
- **内核与镜像**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，ELF **43,087,920 B** sha256 `2d3edd7dd432d6bc5a8fe3412d596bfaf6f5437ef50e4065e3dc7304a2f966fe`；`xorriso` 打包 `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` **47,052,800 B** sha256 `75f0f77dde712aceaed5425723b8830de4f3ed704826b1bf42d24617e6a8e4bd`。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`-vnc :97`，脚本 `.scratch/qmp802_desk.py` + `.scratch/run802_interact.py`，8 张 `.scratch/desk802-01..08.png`）：
  - 约 **3.60 s** 出现 `desktop-ui: ready`，串口四条锚点齐全，无 panic。
  - `01-desktop`：Dock 玻璃面板下青绿/蓝色壁纸被真实模糊；Widgets 卡片与桌面图标保持清晰。
  - `03-dock-hover-files`：Dock 文件槽悬停预览卡与底部玻璃 Dock 同时显示，预览卡软阴影与 Dock 磨砂底不互相污染。
  - `04-launcher-open`：启动器 600×460 面板下 Files 窗口标题/行文本与桌面内容被模糊成柔和色块，面板内搜索框和 18 磁贴清楚，毛玻璃层次明显。
  - `05-settings-open` / `06-settings-closed`：窗口无鬼影，Dock 保持模糊背景；`07-context-hover-display` / `08-context-closed`：右键菜单下方壁纸/窗口被模糊，Esc 关闭后无残留。
  - `desk802-crop-clock.png`：时钟 `00:00` 放大文字经双线性 AA 修复后边缘平滑、无最左鬼影列。

## 产物

- 新增：`docs/adr/ADR-802-AUI玻璃面板真实背景模糊与放大文字抗锯齿.md`、`.scratch/qmp802_desk.py`、`.scratch/run802_interact.py`、`.scratch/desk802-01..08.png`、`.scratch/desk802-crop-{dock,clock}.png`、`.scratch/desk802-serial.txt`、`.scratch/check802.log`。
- 修改：`crates/aui-core/src/lib.rs`、`crates/aui-render/src/lib.rs`、`crates/aui-desktop/src/{paint.rs,lib.rs,tests.rs}`、`kernel/src/main.rs`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`、`docs/adr/INDEX.md`、`BACKLOG.md`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`（desktop-ui 档，43,087,920 B）、`build/release/Aurora-OS-beta-20261223-desktop-ui.iso`（47,052,800 B）。

## 未做 / 诚实边界

- 背景模糊是 2 趟盒式模糊近似高斯（σ≈8.5px），不是精确高斯卷积/采样型 `backdrop-filter`；无 GPU，全部 CPU 整数运算。模糊窗口在面板边缘采用 clamp 采样，未读取面板外一圈底图（临界相位略平，肉眼稳定态无不适）。
- 每次脏区触及玻璃面板会按不动点扩张重绘整块相关面板，换取与整帧渲染逐像素一致；未做专用背板缓存或分块脏调度，复杂场景极端交互性能未做毫秒级基线。
- 文本抗锯齿仍基于 4bit 灰度位图 × 定点双线性（仅整数倍缩放路径）；未引入 FreeType/矢量字体、亚像素 LCD 滤波与字体 hinting。
- 圆角蒙版沿用整数 `row_span`，未给玻璃边缘做额外 1px 抗锯齿；不改变既有几何/token。
- QEMU 仅验证 1280×800 稳定态 8 张截图，未逐毫秒抓帧；默认档 ktests、全量 QEMU 判定矩阵、Miri、真机 0/51 与 ISO 签名未验证；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。