# ADR-799：以 host-ui 当前源码为基准重写 AUI 桌面渲染——8 位 alpha、玻璃面板、宿主几何对齐与脏区收口

状态：已采纳（2026-12-23；`aui-desktop` 宿主测试 **33 passed / 0 failed**、`aui-render` **61 passed / 0 failed**，`aurora.py check` **57/57 ok**，`live-iso,desktop-ui` 内核与桌面 ISO 重建成功，OVMF/KVM QMP 17 张截图复验通过；未改 syscall ABI、锁序、`mm`/`sched`/`trap`）

- 范围：`crates/aui-core/src/lib.rs`、`crates/aui-render/src/lib.rs`、`kernel/src/display/frame.rs`、`kernel/src/main.rs`、`crates/aui-desktop/src/{lib.rs,paint.rs,apps.rs,tests.rs}`、新增 `crates/aui-desktop/assets/wallpaper-1280x800.rgb`、`kernel/fixtures/auicalc.elf`（aui-core/aui-render 变更按 ADR-670/671 同提交更新）、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`、`docs/adr/ADR-799-*.md`、`BACKLOG.md`
- 关联：ADR-796（desktop-ui 镜像首片）、ADR-797（脏矩形合并/MRU 窗口栈/悬停/弹层缓动）、ADR-465/634/640/641（AUI 渲染与计数目标）、ADR-670/671（装配体新鲜度）

## 背景

用户指出 ADR-797 的 AUI 桌面仍与 `crates/host-ui/ui` 当前 Slint 原型差距大，要求“继续优化界面，保证和 host-ui 界面样式完全一致”。本轮以 `crates/host-ui/ui/` 当前源码（`theme/theme.slint`、`main.slint`、`shell/*.slint`、`components/*.slint`、`apps/*.slint`）为权威，重写渲染与状态机，不引入 Slint 或新依赖，保持 `no_std`、零 `unsafe`、零堆（`LARGE_MAX=2048`）。

## 决策

1. **8 位 alpha 写入通路**：`PixelTarget` 增默认 `blend_span(y,x0,x1,argb)`——`argb=(a8<<24)|0xRRGGBB`，默认实现忽略半透明（按不透明 RGB 走 `fill_span`），旧的自定义目标无需修改；`MemoryTarget` 覆盖为 8 位 alpha 混合（含 `y/x` 裁剪、`stride` 隔离、alpha=0/255 快路径）；内核 `Frame::put_alpha` 按当前像素格式掩码位宽缩放前景通道并用同一 8 位 alpha 混合，`FrameTarget::blend_span` 转发到 `put_alpha`。玻璃面板/阴影/半透明文本由此不再被截成 4 位 alpha。
2. **主题与外壳几何按 host-ui 当前源码对齐**：4 套强调色（`#3D5AFE/#60A5FA/#F5A524/#A78BFA`，靛蓝/蓝/琥珀/紫）、6 套壁纸（极光/黄昏/深海/森林/夜空/沙丘；极光用新增 `wallpaper-1280x800.rgb` 3,072,000 B RGB888 原始采样，其余按 host-ui 渐变色标）；任务栏 36px；玻璃 Dock 578×70、9 槽（启动器 + Files/Terminal/Monitor/Browser/Editor/Photos/Settings + 回收站）、槽宽 52 相对 x `[18,89,147,205,263,321,379,450,508]`、分隔线 x=76/437；启动器 600×460、6×3=18 磁贴，tile y=面板+87+行×68；控制中心 300×240、2×2 tile 134×58 + 亮度/音量两条滑块；右键菜单桌面 188×301/9 项、图标 150×134/4 项、标题栏 150×84/3 项；默认 Files(150,70,1000×560) 聚焦、Terminal(400,210,520×290) 在栈内打开；Settings 1018×756 夹到工作区 y=8。
3. **渲染器重写（`paint.rs`）**：自绘圆角/圆/描边/投影/玻璃面板（`#0A1426xx` 底 + 白色顶部渐变 + 1px 高光 + 分层投影）、6 壁纸与 `aurora` 水印、桌面 6 图标与悬停/选中框、Widgets 三卡片、窗口外框与三色圆点、body 圆角裁剪、9 个内置应用（Files/Terminal/Settings/Calculator/Editor/About/Monitor/Browser/Photos）、36px 任务栏、Dock（200×132 活动预览卡 / 非活动气泡）、启动器、控制中心、右键菜单、4bit alpha 文本（ASCII 8 宽/CJK 16 宽）及 24×24 自绘线性图标。新增 `TranslateTarget` 让弹层 140ms 缓动真正以 y 平移绘制（启动器/控制中心 8px、右键菜单 6px）。
4. **脏区覆盖收口**：`Update::push` 合并条件放宽到包围盒面积 `<=` 两块面积和（相邻拼接矩形也合并）；新增 `panel_dirty_rect`（x±10、顶-2、底+36 覆盖投影与 8px 动画位移）、`ctx_dirty_rect`/`control_dirty_rect`/`launcher_dirty_rect`、`dock_hover_dirty`（命中 Dock 时 x±130、top-190、底部 dock+28）、`win_dirty_rect`（x±10、底+30 覆盖 `window_shadow` 外层 l1）；`merge_cursor_move`/`on_click`/`on_right_click`/关闭/最小化/聚焦回退全部把旧新悬停与影子并入 `Update`。
5. **命中语义修复**：右键先命中顶层窗口标题栏，再桌面图标（被窗口遮住的图标不再响应右键）；Dock 预览/气泡、启动器 tile、任务栏 bell/battery/volume/wifi/ime 统一由 `hover_rect_at` 产出；`on_pointer_move` 从旧 Dock 槽滑到新槽合并两槽预览脏区。
6. **测试与基线**：`aui-desktop` 32→33 条宿主测试（重写为 host-ui 对齐测试集，新增 `win_dirty_rect_covers_full_window_shadow`；`partial_dirty_redraw_matches_full_render_after_interactions` 扩为 10 步，新增启动器→设置→关闭设置焦点回退）；`aui-render` 新增 `memory_target_blend_span_mixes_alpha_and_respects_stride`；`docs/BASELINE.md` host_tests 1306，重生 `docs/baseline-snapshot.json`；同步 `docs/design/AUI方案` 中 `frame.rs` 行数 527→560、pub fn 16→18 并登记 `put_alpha`。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-desktop` **33 passed / 0 failed**；`cargo test -p aui-render` **61 passed / 0 failed**；`cargo fmt -p aui-desktop` 通过；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零告警（`aui-text` 3 条、`aui-calc` 1 条既有依赖告警未动）。
- **负样本 / 变异证红**：
  - 首版 `Pen` 只用 x 原点计算 y、`rr` 把绝对坐标当宽高，7 步脏区压力测试在第 5 步红：`首个差异=Some((57,60, 0xFFF2F7FF, 0xFF171D29))`，脏区 `[0,103,360,279]`；改为 `x/y` 双原点 + `d()` 独立缩放后 10 步全绿。该截图同轮的 640×400 渲染从“图标浮到 x 轴高度、白色大块”恢复为正常布局。
  - 首轮 QMP `13-settings-closed-focus-terminal` 可见设置窗口关闭后右侧残留阴影边线；根因 `win_dirty_rect` 仅右+8/底+12，未覆盖 `window_shadow` l1 的 x±10/底+30。修为 x±10/底+30 后重跑，13 图鬼影消失；把底+30 变异回+12，新增 `win_dirty_rect_covers_full_window_shadow` 精确在 `wr.y+wr.h+30` 断言红，还原后绿。
  - `MemoryTarget::blend_span` 单测覆盖半透明红混合结果（`FF102030` + `0x80FF0000` → `FF881018`）、alpha=0/255、越界/倒置、stride=6 第 5 列不越写。
- **内核构建**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功；ELF **42,241,480 B**，sha256 `73d18a32a16fc65e902d9e9be85f4b3d5aba1c3b393caf538f04e0ce8aa4bf86`。
- **桌面 ISO**：`build/release/Aurora-OS-beta-20261222-desktop-ui.iso`，**46,204,928 B**，sha256 `b623ed14f756663afd7c35149465b0db0f051f7f7dd594f7bbbab5fe19d57a32`（覆盖上一版同路径交付物）。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`-vnc :96`，脚本 `.scratch/run798_interact.py`，17 张 `.scratch/desk798-01..17.png`）：
  - 约 **4.20 s** 出现 `desktop-ui: ready`，四条串口锚点齐全；首帧脏矩形 `n=2`。
  - `01-desktop`：6 桌面图标/三组 Widgets（被默认 Files 部分遮挡，z-order 与 host-ui 一致）/Files(150,70) 聚焦、Dock 玻璃面板与焦点红条、36px 任务栏、`aurora` 水印；`02-dock-hover-files`/`03-dock-hover-terminal` 显示 200×132 活动预览卡并在槽间切换；`04-terminal-focused` 点击终端槽后焦点与预览迁移；`05-terminal-maximized`/`06-terminal-restored` 标题栏双击最大化/还原。
  - `07-launcher-open`/`08-launcher-hover-settings`/`09-settings-open`：启动器 600×460、18 磁贴与悬停高亮，点击设置磁贴打开 1018×756 设置窗口；`10-settings-hover-swatch`/`11-settings-wallpaper-next`/`12-settings-accent-amber`：壁纸切黄昏、强调色切琥珀（侧栏选中/滑块/开关同步）；`13-settings-closed-focus-terminal`：关闭设置后阴影清理干净、焦点回退 Terminal。
  - `14-control-center-open`/`15-control-wifi-toggled`：控制中心 2×2 tile 与双滑块显示、Wi-Fi 开关状态切换；`16-context-hover-display`/`17-context-opened-settings`：桌面右键 9 项菜单翻转夹紧到屏幕内并显示悬停行，点击“刷新”项关闭菜单。
- **静态门禁**：`aurora.py check` **57 ok / 0 FAIL**（日志 `.scratch/check799.log`）；synced `check-doc-counts`（frame.rs 560 行）与 `check-doc-numbers`（host_tests 1306）。

## 产物

- 修改：`crates/aui-core/src/lib.rs`、`crates/aui-render/src/lib.rs`、`kernel/src/display/frame.rs`、`kernel/src/main.rs`、`crates/aui-desktop/src/{lib.rs,paint.rs,apps.rs,tests.rs}`、`kernel/fixtures/auicalc.elf`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`。
- 新增：`crates/aui-desktop/assets/wallpaper-1280x800.rgb`、`docs/adr/ADR-799-*.md`、`.scratch/qmp798_desk.py`、`.scratch/run798_interact.py`、`.scratch/desk798-*.png`、`.scratch/desk798-serial.txt`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`（desktop-ui 档，42,241,480 B）、`build/release/Aurora-OS-beta-20261222-desktop-ui.iso`（46,204,928 B）。

## 未做 / 诚实边界

- **不是像素级全量复刻**：host-ui 有 17 个应用、21 个设置页；AUI 内置 9 个核心应用，启动器第 8..15 项目前只有视觉磁贴，点击关闭启动器后 no-op；Settings 只保留“显示与外观/桌面/系统”3 个分栏，未移植 host-ui 全部设置页与搜索索引。外壳、任务栏、Dock、启动器、控制中心、右键菜单和 9 个内置应用主画面按 host-ui 当前源码几何/配色对齐，但不宣称全部应用页面逐像素一致。
- 文本仍为 16 行 4bit alpha 位图字形（ASCII 宽 8、CJK 宽 16，无矢量字号/半宽 CJK）；图标为 24×24 自绘线性图标，不是 host-ui SVG 的像素等价；玻璃效果用半透明底 + 顶部渐变 + 描边 + 分层投影近似，未实现真实背景模糊/折射（host-ui 原生也没有在 AUI 侧接合成器模糊）。
- 天气、CPU/内存/磁盘、电池、通知内容等为 host-ui 原型同口径的演示静态值；时钟由 `uptime_micros` 派生 `HH:MM`，不伪造 RTC 日期；文件/终端是进程内演示模型，未接 VFS/真实 shell；窗口缩放、多桌面、通知中心、网络/日历弹层、中文输入法、无障碍树未实现。
- QMP 只在 1280×800 逐项验收 17 张稳定态截图，未逐毫秒抓弹层缓动中间帧（缓动由宿主测试覆盖）；640×400 小屏渲染仅宿主测试不 panic；默认档 ktests/全量 QEMU 判定矩阵、Miri、真机 0/51 与 ISO 签名均未验证；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。
