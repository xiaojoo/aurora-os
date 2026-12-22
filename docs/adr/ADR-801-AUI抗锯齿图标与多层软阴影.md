# ADR-801：AUI 桌面抗锯齿矢量图标与解析圆角软阴影

状态：已采纳（2026-12-23；`aui-desktop` 宿主测试 **38 passed / 0 failed**、`aui-render` **61 passed / 0 failed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**，`live-iso,desktop-ui` 内核与桌面 ISO 重建，OVMF/KVM QMP 8 张截图复验通过；未改 syscall ABI、锁序、`mm`/`sched`/`trap`，未引入新依赖/堆/`unsafe`）

- 范围：修改 `crates/aui-desktop/src/{paint.rs,lib.rs,tests.rs}`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`、`docs/adr/ADR-801-*.md`、`BACKLOG.md`
- 关联：ADR-796（desktop-ui）、ADR-797（脏区/栈/悬停）、ADR-799（按 host-ui 重写渲染与 8 位 alpha）、ADR-800（Files/Monitor 升级）；host-ui 视觉依据 `crates/host-ui/ui/components/{window-frame,glass-panel}.slint`、`ui/theme/theme.slint`

## 背景

ADR-800 交付后用户指出“桌面图标、窗口阴影都不够精细”。旧实现中：

- 图标是 4bit 位图/整数像素硬边线条，斜线与圆角呈锯齿，圆角矩形/圆环没有抗锯齿覆盖；修改 `Pen` 变量尺寸时还会出现填充块。
- 窗口与面板投影是两层硬边圆角填充（`window_shadow` / `glass_panel`），边缘台阶明显，扩散范围仅 x±10、底部 +30；Dock 悬停预览与气泡投影也是硬边。

本轮在不引入浮点、堆分配、新依赖与 `unsafe` 的约束下，把图标光栅化改为 SDF 抗锯齿，把投影改为按圆角矩形有符号距离计算的解析软阴影，并保持与 `crates/host-ui` token 一致。

## 决策

1. **图标 SDF 抗锯齿**（`paint.rs` 的 `Pen`）：
   - 坐标使用 1/4 像素定点（`p4x/p4y`），24×24 viewBox 的整数坐标映射到屏幕像素后保留亚像素精度；描边半径 `stroke_r4`、圆角半径 `radius_r4` 同样为 1/4 像素定点。
   - 新增 `rrect_sd8`（圆角矩形 SDF，单位 1/8 像素）、`cov8(sd8)`（8 单位宽线性覆盖过渡）与 `blend_cov`；`rrect_g` 支持填充与描边，`line_g` 为圆头线段距离场，`ring`/`ring_ex`/`ring_gap` 为圆环 SDF，`arc_upper`/`arc_lower`/`arc_right` 用 24 段折线配 AA，`moon` 用两圆 SDF 差集，`dot`/`fr`/`rr`/`ln` 均基于同一套覆盖混合。
   - `draw_icon` 签名与现有 60 余个 `Icon` 分支保持不变，所有桌面、Dock、启动器、文件/设置/监视器图标自动获得抗锯齿边缘；删除无调用者的旧 `line_px`、`blend_circle`。
2. **解析圆角矩形软阴影**（`paint.rs`）：
   - 新增 `soft_shadow(t, r, corner, spread, off_y, peak_alpha)`：按圆角矩形 SDF 计算阴影浓度，SDF 与几何统一用 1/16 像素定点（16 单位/像素），无浮点、无堆、逐行相同 alpha 合并为 `blend_span` 扫描线游程。
   - 曲线：边界外 `peak/2` 向外二次衰减到 0；边界内由 `peak/2` 以 smoothstep 平滑升到峰值 `peak`，与外部在 `sd=0` 连续。
   - 新增 `glass_panel_ex(...)` 以软阴影替代 `glass_panel` 的两层硬边投影，玻璃底/顶部渐变/高光描边逻辑不变。
   - `window_shadow`：聚焦 `WIN_SHADOW_SPREAD_FOCUS=48 / WIN_SHADOW_OFFSET_Y=22 / peak=0xA6`，非聚焦 `32 / 22 / 0x66`，对齐 host-ui `window-frame.slint` 的 blur 60/40、y=22、`#000000A6`/`#00000066`。
   - 面板常量：`PANEL_SHADOW_SPREAD=32`、`PANEL_SHADOW_OFFSET_Y=18`、`PANEL_SHADOW_ALPHA=0x61` 对齐 host-ui `glass-panel.slint` 的 blur 40/y=18/`#00000061`；菜单常量 `MENU_SHADOW_SPREAD=20`、`MENU_SHADOW_OFFSET_Y=10`、`MENU_SHADOW_ALPHA=0x8C` 对齐 `Theme.shadow`。
   - 所有 Docks/启动器/控制中心/Widgets 使用面板参数；桌面/窗口/图标右键菜单、Files“更多”菜单、Dock 悬停预览卡与文字气泡均改用 `soft_shadow`。
3. **脏区与关闭路径同步**：
   - `win_dirty_rect` 扩为 x±48、顶部 26（48-22）、底部 70（48+22）；`panel_dirty_rect` 扩为 x±36、顶部 20、底部 56（含 4/6px 余量）；`dock_hover_dirty` 原有 130/190/28 边距已覆盖新预览阴影。
   - `on_key(0x1B)` 关闭右键菜单原返回 `ctx_rect()`（只重绘菜单本体），在新软阴影下会留下阴影鬼影；改为返回 `ctx_dirty_rect()` 完整包含外扩阴影，并在 `context_menu_desktop_icon_and_window` 增加回归断言。
4. **测试与质量收口**：
   - 更新 `win_dirty_rect_covers_full_window_shadow` 到新阴影几何。
   - 新增 `desktop_icons_have_antialiased_coverage`：统计全部桌面图标盒子内混色数 >10（旧硬边仅少数颜色），保证 AA 覆盖真实存在。
   - 新增 `window_shadow_gradient_is_soft`：`wallpaper=5`，在 Files 窗口左侧 y=270 采样 x 偏移 `[-46,-36,-26,-16,-6]`，断言亮度严格递减（旧两层硬边在 -46..-16 完全平坦）。
   - `cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零告警：修正 `as i32`/`as u32` 冗余转换，对内部绘图原语 `rrect_g`/`ring_gap` 显式 `#[allow(clippy::too_many_arguments)]`。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-desktop` **38 passed / 0 failed**（36→38）；`cargo test -p aui-render` **61 passed / 0 failed**；`aui-desktop` clippy 零告警（`aui-text` 3 条、`aui-calc` 1 条既有依赖告警未动）。
- **基线 / 静态门禁**：`docs/BASELINE.md` host_tests 1309→**1311**，`gen_baseline_snapshot.py --write` 重生 `docs/baseline-snapshot.json`（tests=1311、checks=57）；`PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python3 tools/aurora.py check` **57/57 ok、0 FAIL**（`.scratch/check801.log`）。
- **开发中由测试/渲染证红并修复的真实缺陷**：
  - `soft_shadow` 与 `rrect_sd8` 的圆角矩形内部项误写为 `qx.min(qy).min(0)`，导致窗口外整块被填成峰值 alpha；修正为 `qx.max(qy).min(0)` 后阴影梯度正常。
  - `rrect_sd8` 将已为 `8*px+4` 的样本坐标再次乘 2，圆角矩形描边/填充全部消失（桌面“此电脑”只见底座、终端只见 `>_`）；修正为 `px8 - cx2` 后图标完整。
  - 首轮 QMP `desk801-08-context-closed` 在 Esc 关闭右键菜单后留下矩形阴影鬼影；`on_key(0x1B)` 改用 `ctx_dirty_rect()` 后重跑 QMP，`08-context-closed` 画面干净（123,213 B 桌面 vs 122,934 B 关闭后仅时钟差异）。
- **内核与镜像**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，ELF **42,988,440 B** sha256 `66e91fb857d319728ba05985df15c385de2db81e3e52fc2e5074c0ab86abdc24`；`xorriso` 打包 `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` **46,952,448 B** sha256 `626391de1e403f334b2abcd638b11cac8b6d413d06396127a9068474074fd15d`。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`-vnc :97`，脚本 `.scratch/qmp801_desk.py` + `.scratch/run801_interact.py`，8 张 `.scratch/desk801-01..08.png`）：
  - 约 **3.60 s** 出现 `desktop-ui: ready`，串口四条锚点齐全（beta 产品档、1280x800 双缓冲、ready 事件循环、首帧脏矩形 n=3），无 panic。
  - `01-desktop`：桌面“此电脑/文档/终端/回收站/项目资料/待办.txt”图标圆角、斜线、终端框、显示器底座均完整且边缘平滑；Files 窗口四周为连续衰减的柔和阴影；Dock 面板、Widgets 卡片阴影柔和。
  - `02-desktop-icon-hover`：首图标悬停高亮底块保留 AA 边缘。
  - `03-dock-hover-files`：Dock 文件槽悬停预览卡 200×132 与标题气泡带柔和软阴影。
  - `04-launcher-open`：启动器 18 个磁贴图标（文件/终端/任务监视器/设置/浏览器/文本编辑/图片/计算器/日历/音乐/相机/邮件/地图/软件中心/安全中心/磁盘工具/辅助功能/关于本机）全部完整抗锯齿；面板阴影柔和。
  - `05-settings-open` / `06-settings-closed`：设置窗口侧栏与标题栏图标精细；关闭后窗口阴影无残留（局部脏区覆盖完整）。
  - `07-context-hover-display` / `08-context-closed`：桌面右键菜单 188×301 带软阴影、“显示设置”悬停高亮；Esc 关闭后无阴影鬼影。

## 产物

- 新增：`docs/adr/ADR-801-AUI抗锯齿图标与多层软阴影.md`、`.scratch/qmp801_desk.py`、`.scratch/run801_interact.py`、`.scratch/desk801-01..08.png`、`.scratch/desk801-serial.txt`、`.scratch/check801.log`。
- 修改：`crates/aui-desktop/src/{paint.rs,lib.rs,tests.rs}`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`、`BACKLOG.md`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`（desktop-ui 档，42,988,440 B）、`build/release/Aurora-OS-beta-20261223-desktop-ui.iso`（46,952,448 B）。

## 未做 / 诚实边界

- 阴影是**解析 SDF 软阴影**，不是 host-ui 的真实高斯模糊；扩散半径/峰值/偏移按 host-ui token 调整，观感一致但非逐像素同实现。
- 图标是自研 SDF 光栅化，不是 SVG 渲染器；与 host-ui SVG 图标同源几何/线宽语义，但不宣称与 Slint 渲染结果逐像素等价。
- 文本仍为 4bit 位图字形；玻璃面板仍无真实背景模糊，仅混合半透明底色。
- QEMU 仅验证 1280×800 稳定态 8 张截图，未逐毫秒抓帧；640×400 仅宿主渲染不 panic；默认档 ktests、全量 QEMU 判定矩阵、Miri、真机 0/51 与 ISO 签名未验证；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。