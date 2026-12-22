# ADR-803：AUI 桌面 Fluent 2 / Windows 11 视觉重做与圆角解析抗锯齿

状态：已采纳（2026-12-23；用户明确要求“还是没有达到 Windows 11 的渲染效果，参考网上开源项目，实现比肩 Windows 11”，并已裁决视觉不再对齐 `host-ui` 真值源；`aui-desktop` 宿主测试 **41 passed / 0 failed**、`aui-core` **105 passed**、`aui-render` **61 passed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**，`live-iso,desktop-ui` 内核与桌面 ISO 重建，OVMF/KVM QMP 9 张截图复验；未改 syscall ABI、锁序、`mm`/`sched`/`trap`，未引入新依赖/堆/`unsafe`/浮点）

- 范围：修改 `crates/aui-desktop/src/{lib.rs,paint.rs,tests.rs}`，新增 `docs/adr/ADR-803-*.md`，并同步 `docs/adr/INDEX.md`、`BACKLOG.md`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`
- 关联：ADR-796（desktop-ui）、ADR-797（脏区/栈/悬停/缓动）、ADR-799（8 位 alpha 与 host-ui 重写）、ADR-800（Files/Monitor）、ADR-801（SDF 图标与解析软阴影）、ADR-802（玻璃背景模糊与放大文字 AA）

## 背景

ADR-802 交付后，AUI 虽有真实背景模糊、软阴影与抗锯齿图标，但整体气质仍明显偏离 Windows 11：

- 深蓝黑底、整圈蓝色焦点外框、左上红黄绿三点、居中标题、厚气泡按钮；
- 图标统一套深色方块底，Dock 是单色线稿图标、带红色活动线；
- 启动器是方形图标底块，玻璃只有模糊没有 Acrylic 中性颗粒；
- 没有 Mica 标题栏、没有右上 46×32 caption 按钮，窗口/玻璃圆角仍是硬边阶梯。

开源侧调研了 QFluentWidgets（Fluent 风格控件与配色）、WinRust（`rust-explorer`/`rtaskmgr-win32` 的 Win11 观感）以及 `taut` 0.9.1（Rust 零依赖 GUI 的 Win11 截图示例），只取设计 token 与布局规律，不引入依赖、不复制代码。

## 决策

1. **Fluent 2 深色主题 token（`lib.rs`/`paint.rs`）**：
   - 基底改中性灰 `#0C0C0C` / `#181818` / `#202020` / `#2C2C2C`，卡片 `#2B2B2B`、控件 `#2D2D2D`、悬停 `#383838`、分隔 `#333333`、描边 `#3A3A3A`；
   - 文字三级 `#FFFFFF` / `#C5C5C5` / `#8A8A8A`；警告 `#FF99A4`；终端/编辑器使用各自中性深底；
   - 默认强调色改为 Win11 深色亮蓝 `#4CC2FF`，强调色上文字用近黑 `#0A0A0A`，色板保留 4 色（默认蓝/天蓝/琥珀/紫）。
2. **Windows 11 窗口外壳**：
   - 标题栏高 `WINDOW_TITLEBAR_H=32`，窗口圆角 `WINDOW_RADIUS=8`，最大化直角且不出阴影；
   - 外框由整圈蓝改为中性 hairline：聚焦混白 18%（`#484848`）、失焦 9%（`#343434`）；
   - 标题栏用壁纸低比例混色模拟 Mica；非 Files 窗口左侧 16×16 应用图标 + 左对齐半粗体标题；
   - 右上 caption 按钮 `46×32`（最小化 / 最大化或还原 / 关闭），关闭悬停 `#C42B1C`；所有应用内容（含 Files 自绘顶栏）之后统一后置绘制，保证可见可点；旧 `dot_rect`/`dots_hover` 删除，测试改为 `window_caption_hover_and_close_min_max`。
3. **Acrylic 材质**：
   - 保留 ADR-802 的真实背景模糊与 `glass_panel_ex`；玻璃面板改为中性 Acrylic 底（`#1C1C1E` 附近、`0xDC` 级 alpha）+ 极轻顶部提亮渐变；
   - 新增确定性整数哈希 `acrylic_noise` 单像素颗粒；首版 ±3% 在 2× 放大下颗粒过重，收敛为白 alpha 2..5、黑 alpha 2..3，保持磨砂感但不再像静态噪点；
   - 任务栏也接入 `blur_backdrop` + 中性底 + 颗粒，并加入 `expand_glass_clip` 保证部分脏区与整帧一致。
4. **桌面 / Dock / 启动器 / 控制中心 / 右键菜单**：
   - 桌面图标去掉统一方块底与描边，改为彩色 SDF 图标 + 1px 下方投影 + 白字黑描影；悬停/选中改 4px 圆角半透明高亮，选中混入强调色；
   - Dock 改中性 Acrylic、4px 悬停、强调色活动指示线（聚焦 16×3、失焦 4×3，去掉红线）；图标改用与启动器一致的 Fluent 彩色调色板（`dock_icon_color`），悬停预览卡标题与预览图标同样彩色化；
   - 启动器改 Win11 开始菜单：搜索框 4px 圆角 + 底部强调色下划线、彩色无框 36px 图标、中性 Acrylic、底部账户/电源行；
   - 控制中心开启磁贴改实心强调色 + 近黑文字，关闭态中性控件底；右键菜单改中性悬停与 8px Acrylic 卡片。
5. **Files / Settings 应用**：
   - 导航选中改 Win11“中性底 + 左侧 3px 强调竖条”，不再整行蓝色胶囊；
   - 卡片圆角 8、输入框/按钮圆角 4；Files 工具条去气泡化（静止透明、悬停白 7%）；`FILES_TOPBAR_H=38` 保持原有 card y=108 几何；
   - Settings 页头去底块图标、标题 SemiBold；分段控件/开关/滑块/排序项/系统卡片同步 Fluent 化。
6. **圆角外缘解析抗锯齿**：
   - 复用 ADR-801 的 `rrect_sd8`/`cov8` 1/8 像素解析覆盖率，新增 `CornerBg`/`capture_corners`/`aa_round_corners`；
   - 绘制前按像素抓取四个角块背景（半径上限 8，固定 64 槽/角，不随容量膨胀），绘制后用 `背景×(1-cov) + 外缘色×cov` 写回 `cov<255` 的像素，同时覆盖硬蒙版外侧半覆盖像素；
   - 窗口外缘色取 `window_border_color(focused)`；Dock/启动器/控制中心/右键菜单取各自中性底混白 15% 的描边色；
   - 部分脏区一致性：`ClipTarget::read_pixel` 只允许读裁剪内像素，因此按像素位图记录哪些角像素已抓取；裁剪覆盖到的角像素先重画壁纸/图标/Widgets 背景再抓取，裁剪外角像素保持上一帧结果，从而在不扩张裁剪矩形的前提下保证局部重绘与全屏逐像素一致；
   - 窗口与 Dock 在稳定态（弹层 `dy==0`）启用；弹层 140ms 入场平移期间跳过 AA，落位后生效。
7. **测试与质量**：
   - 更新主题 token/强调色、caption 悬停/关闭、焦点边框像素、Settings 搜索框 y 等既有断言；
   - 新增 `paint::tests::round_corner_aa_blends_partial_coverage_and_skips_full_ones`：合成 32×32 平背景验证圆角弧线存在中间覆盖像素，且不调用 AA 的硬边负样本中间像素数为 0（变异证红）。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-desktop` **41 passed / 0 failed**（40→41，新增圆角 AA 用例）；`cargo test -p aui-core` **105 passed**；`cargo test -p aui-render` **61 passed**；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 aui-desktop 零告警（`aui-text` 3 条、`aui-calc` 1 条既有依赖告警未动）。
- **开发中由测试证红并修复的真实缺陷**：
  - 首版 `draw_icon` 用错 `draw_text_center_semi` / 常量导致未用告警，已清掉死代码；
  - 首版圆角 AA 用“已画前景与捕获背景混合”，导致 `partial_dirty_redraw_matches_full_render_after_interactions` 与 `monitor_tabs_sorting_and_end_process` 红：局部重绘的扩张裁剪碰到窗口单个角时，硬蒙版像素被重画而 AA 被跳过；改为按像素抓取 + 解析覆盖率直接与已知外缘色混合后转绿；
  - 曾尝试把窗口加入 `expand_glass_clip`，被 `render_clipped_never_touches_outside_pixels` 证明破坏裁剪契约，已撤回；最终方案不改变 `render` 裁剪范围；
  - 圆角 AA 首版只改硬蒙版内侧像素（合成用例仅 1 个中间色），改为同时覆盖硬蒙版外侧半覆盖像素后圆角弧线两侧连续。
- **基线 / 静态门禁**：`docs/BASELINE.md` host_tests 1313→**1314**，`gen_baseline_snapshot.py --write` 重生 `docs/baseline-snapshot.json`；`PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python3 tools/aurora.py check` **57/57 ok、0 FAIL**（`.scratch/check803.log`）。
- **内核与镜像**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，ELF **43,165,624 B** sha256 `d8254241ddfc928b01fad68d926605b523bc8638d463dfd4269dcadf6f0daded`；`xorriso` 打包 `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` **47,128,576 B** sha256 `967b4e71362155c2b2b95496db48e7a4e90b3fd8f38a908b8b49bee96671567f`（覆盖同路径 ADR-802 旧版）。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`-vnc :97`，脚本 `.scratch/qmp803_desk.py` + `.scratch/run803_interact.py`，9 张 `.scratch/desk803-01..09.png`）：
  - 约 **3.60 s** 出现 `desktop-ui: ready`，串口四条锚点齐全，无 panic / 无 desktop-ui 错误行。
  - `01-desktop`：Fluent 中性深灰 Files 窗口、左对齐标题、右上 caption、彩色 Dock 图标、Acrylic 颗粒与圆角平滑。
  - `03-dock-hover-files`：Dock 文件槽悬停预览卡以彩色文件夹图标显示，软阴影与 Dock 磨砂底无互相污染。
  - `04-launcher-open`：Win11 开始菜单式 600×460 面板，搜索框底部强调色线、18 个彩色无框图标、圆角平滑。
  - `05-settings-open` / `06-caption-close-hover` / `07-settings-closed`：Settings 窗口右侧关闭按钮悬停呈 `#C42B1C` 红底白叉；关闭后无残影，焦点回退 Files。
  - `08-context-hover-display` / `09-context-closed`：右键 Acrylic 菜单中性悬停行、圆角平滑；Esc 关闭后无残留。
  - 宿主 8 态预览（`.scratch/host803-*.png`）与 QEMU 同源渲染一致，用于交互截图的快速迭代。

## 产物

- 新增：`docs/adr/ADR-803-AUI-Fluent2与Windows11视觉重做.md`、`.scratch/qmp803_desk.py`、`.scratch/run803_interact.py`、`.scratch/desk803-01..09.png`、`.scratch/desk803-serial.txt`、`.scratch/check803.log`。
- 修改：`crates/aui-desktop/src/{lib.rs,paint.rs,tests.rs}`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`、`docs/adr/INDEX.md`、`BACKLOG.md`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`（desktop-ui 档，43,165,624 B）、`build/release/Aurora-OS-beta-20261223-desktop-ui.iso`（47,128,576 B）。

## 未做 / 诚实边界

- 仍是 1280×800 @ 1× CPU 整数光栅化，无 GPU/合成器，不宣称与 Windows 11 逐像素等价；整体为 Fluent 2 深色 token + Win11 布局/材质规律的自研近似。
- 文字仍为 4bit 灰度位图字形（1× 不经过矢量字体），小字号中文/标题笔画与 ClearType 有差距；未引入 FreeType/矢量字体与亚像素 LCD 滤波。
- Mica 标题栏是壁纸混色近似而非逐像素壁纸采样；Acrylic 是“真实盒式背景模糊 + 中性底 + 确定性哈希颗粒”，非 DWM 的真实噪声纹理与 GPU 合成。
- 圆角解析 AA 仅覆盖半径 ≤8 的四角 8×8 像素块；弹层入场 140ms 平移期间跳过 AA；Dock/任务栏仍是“底部状态栏 + 悬浮 Dock”的混合布局，未重构为纯 Win11 单任务栏。
- 仅验证 QEMU/OVMF/KVM 1280×800 稳定态 9 张截图的交互路径；默认档 ktests、全量 QEMU 判定矩阵、Miri/CI、VMware、真机 M7（0/51）、ISO 签名均未复跑/未验证；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。