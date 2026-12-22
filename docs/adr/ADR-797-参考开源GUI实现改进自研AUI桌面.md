# ADR-797：参考开源 GUI 实现改进自研 AUI 桌面——脏区合并、窗口栈、悬停反馈、弹层缓动与标题栏双击

状态：已采纳（2026-12-22；`aui-desktop` 宿主测试 **34 passed / 0 failed**，`aurora.py check` **57/57**，`desktop-ui` 档内核与更新后的桌面 ISO 构建成功，OVMF/KVM QMP 交互截图通过；未改内核事件循环契约与 syscall ABI）

- 范围：`crates/aui-desktop/src/lib.rs`、`src/paint.rs`、`src/tests.rs`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/adr/ADR-797-*.md`、`BACKLOG.md`
- 关联：ADR-796（自研 AUI 系统桌面与 `desktop-ui` 镜像）、ADR-461/466/467/468/471/473/474（AUI L0/控件/壳/文本/合成器/输入/计算器）、ADR-694/719（文档数字门禁）

## 背景

用户要求“gui 的代码参考一下当前 github 上一些开源项目”。本轮在 2026-12-22 查询了活跃开源 GUI 项目的仓库元数据并下载关键源文件对照（`.scratch/refs/`），只把适合本仓库 `no_std`、零 `unsafe`、零堆约束的机制落到 `crates/aui-desktop`，不引入新依赖：

| 开源项目 | 本轮读取的实现 | 借鉴点 |
|---|---|---|
| LVGL (`lvgl/lvgl`, C, MIT) | `src/core/lv_refr.c`、`src/misc/lv_area.c` | `lv_refr_join_area` 反复检查可合并脏区，仅当包围盒面积 **小于**两块面积和才合并；`lv_inv_area` 丢弃已被覆盖的脏区 |
| Slint (`slint-ui/slint`, Rust) | `internal/core/partial_renderer.rs` | `DirtyRegion` 固定容量 3，丢弃被包含矩形、替换包含旧矩形的新矩形，满额时把新矩形并入增长最小的旧矩形；允许合并结果比真实并集略大 |
| egui (`emilk/egui`, Rust) | `crates/egui/src/animation_manager.rs`、`context.rs` | `AnimationManager` 的按时间连续动画（可从中断值继续）；按需重绘与控件悬停/焦点语义 |
| SerenityOS (`SerenityOS/serenity`, C++) | `Userland/Services/WindowServer/Compositor.cpp` | 屏幕脏矩形、光标恢复、按窗口栈合成与窗口过渡 |
| embedded-graphics (`embedded-graphics/embedded-graphics`, Rust) | `src/draw_target/mod.rs` | `DrawTargetExt` 的裁剪/平移视图（与 AUI `ClipTarget` 思路一致） |

另检查了 `Immediate-Mode-UI/Nuklear`、`redox-os/orbital`、`linebender/vello`、`makepad/makepad` 的活跃度与定位；它们分别偏即时模式、微内核窗口服务或新一代 GPU 渲染栈，本轮不引入依赖、不做架构迁移。

主要来源 URL（逐字，均为本轮读取）：

- https://raw.githubusercontent.com/lvgl/lvgl/master/src/core/lv_refr.c
- https://raw.githubusercontent.com/lvgl/lvgl/master/src/misc/lv_area.c
- https://raw.githubusercontent.com/slint-ui/slint/master/internal/core/partial_renderer.rs
- https://raw.githubusercontent.com/emilk/egui/main/crates/egui/src/animation_manager.rs
- https://raw.githubusercontent.com/emilk/egui/main/crates/egui/src/context.rs
- https://raw.githubusercontent.com/SerenityOS/serenity/master/Userland/Services/WindowServer/Compositor.cpp
- https://raw.githubusercontent.com/embedded-graphics/embedded-graphics/master/src/draw_target/mod.rs

## 决策

1. **脏矩形集合（LVGL / Slint 风格）**：`Update` 仍保持最多 4 条（每帧 `present()` 次数硬上界），但 `push` 改为：
   - 新矩形被已有矩形包含 → 直接丢弃；新矩形包含旧矩形 → 移除旧矩形再插入；
   - 未满 4 条追加；满 4 条并入包围盒增量最小的旧矩形（同增量取靠前者，结果确定）；
   - 随后反复合并“包围盒面积 < 两块面积之和”的矩形对直到稳定（恰好相邻、面积相等不合并）。
   合并只放大覆盖范围、不缩水；光标移动、窗口拖动等旧/新脏区共用同一集合。
2. **窗口栈与 MRU 焦点回退（窗口管理器风格）**：`Desktop` 新增 `stack: [u8; APP_COUNT]`（底 → 顶）；打开/聚焦时 `stack_push` 先移除再压栈；最小化/关闭时 `stack_remove`；`top_app_at`、绘制遍历改为按栈从顶/从底；焦点窗口最小化或关闭后回退到栈中下一个可见窗口（而不是清空焦点），无可见窗口才为 `None`。
3. **统一的悬停命中与高亮（egui 风格）**：新增 `hover_rect_at(x, y)` 按与点击一致的优先级返回唯一悬停控件矩形（右键菜单行 → 启动器磁贴 → 控制中心控件 → 顶栏控制中心 → Dock 槽 → 顶层窗口标题栏三按钮/应用控件 → 桌面图标）；模态弹层打开时抑制底层命中。绘制侧统一用 `hover_is(r)`：
   - 修复了仅按坐标判断导致“被窗口遮挡的桌面图标/下层窗口行仍被高亮”的脏区泄漏（模态测试先后在“文件回此电脑”“最小化关于”抓到 `diff=2410` 与 `diff=71`）；
   - 悬停视觉覆盖 Dock 槽、桌面图标、窗口三按钮、计算器键、文件侧栏/文件行、设置页签/壁纸色块/强调色/分段/排序、启动器磁贴、控制中心与右键菜单行；`on_click` / `on_pointer_move` / `on_right_click` 把旧/新悬停矩形并入 `Update`。
4. **弹层展开缓动（egui `Anim` 风格）**：启动器、控制中心、右键菜单打开时记录 `Anim::new(now, 140ms, EaseOut)`；`tick` 推进动画、返回对应弹层面板脏区并在超过时长后清动画；时钟未知/丢失/回拨时直接落到终态，避免卡半开；`tick(None)` 不启动新动画，既有交互像素断言不变。绘制用 `reveal_clip` + 内层 `ClipTarget` 实现顶部向下揭示，起始帧高度至少 1px。
5. **标题栏双击最大化（egui 多击判定风格）**：`now_ms` 存在时记录标题栏空白处首击 `(app, x, y, ms)`；400ms 内、位移 ≤6px 的第二次点击切换最大化并清除拖动；点击最小化/最大化/关闭按钮清空缓存；无时钟时不做双击判定。无时钟下原拖拽逻辑不变。
6. **测试与基线**：`aui-desktop` 测试 29→34：
   - 更新 `dock_open_focus_minimize_restore` 为 MRU 断言（最小化 Calculator 后焦点回退 Files）；
   - 新增 `update_dedup_replaces_and_merges_only_when_smaller`、`window_stack_mru_and_focus_fallback`、`titlebar_double_click_thresholds_and_toggle`、`overlay_animation_tick_converges_and_falls_back_on_clock_loss`、`hover_regions_suppress_under_overlays_and_keep_dirty_render_in_sync`；
   - `dirty_rect_updates_match_full_render` 继续作为增量渲染与全屏渲染逐像素等价的硬闸；
   - `docs/BASELINE.md` 宿主测试 1301→1306，重生 `docs/baseline-snapshot.json`。

## 判据与读数（2026-12-22）

- **宿主测试**：`cargo test -p aui-desktop` → **34 passed / 0 failed / 0 ignored**；`cargo fmt -p aui-desktop -- --check` 通过；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零警告（`aui-text` 3 条、`aui-calc` 1 条为既有依赖警告，未在本片改动）。
- **负样本 / 变异证红（实测过程）**：
  - 引入悬停高亮但仅按坐标判断时，`dirty_rect_updates_match_full_render` 在“文件回此电脑”红：`diff=2410 first=(141,50)`（被窗口遮挡的桌面图标悬停高亮只重绘了局部）；改用 `hover_rect_at` 后又在“最小化关于”红：`diff=71 first=(255,213)`（下层 Files 行的悬停高亮落在暴露条带）；把绘制侧统一为 `hover_is` 后通过。
  - `update_dedup_replaces_and_merges_only_when_smaller` 明确断言：被包含丢弃、包含替换、恰好相邻不合并、重叠省面积才合并、远离保持两条。
  - 标题栏双击测试断言：位移 >6px 不算双击、间隔 >400ms 不算双击、阈值内第二次切换最大化、再次双击还原。
- **内核构建**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功；桌面档内核 ELF **38,596,488 B**，sha256 `23f3c82566b9ee7e79d5b25e8480467fedf09b7022f5893b6a5f49c719500220`。
- **桌面 ISO**：`build/release/Aurora-OS-beta-20261222-desktop-ui.iso`，**42,559,488 B**，sha256 `85a5d2ee5bebc47f605a930c0a26a097d56d76c38be505575a6669a796f1fce0`（替换上一版同路径交付物）。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`-vnc :96`，脚本 `.scratch/run797_interact.py`，12 张截图 `.scratch/desk797-01..12.png`）：
  - 启动后约 **3.40 s** 串口出现 `desktop-ui: ready`，四条 `desktop-ui` 锚点齐全。
  - `02-dock-hover-files`：指针在文件 Dock 槽时背景高亮；`03-icon-hover-terminal`：终端桌面图标悬停高亮。
  - `04-terminal-open` 后标题栏双击 → `05-terminal-maximized-dblclick` 终端铺满最大化区域（顶栏下至 Dock 上）；在最大化标题栏双击 → `06-terminal-restored-dblclick` 还原。
  - 启动器展开后悬停“设置”磁贴 → `07-launcher-hover-settings` 磁贴背景/描边高亮，点击进入 `08-settings-open`；悬停“黎明”壁纸 swatch → `09-settings-hover-swatch` 强调色描边。
  - 关闭设置后 → `10-settings-closed-focus-terminal`：终端保持/恢复聚焦并显示窗口描边。
  - 桌面右键菜单悬停“更换壁纸” → `11-ctx-hover-wallpaper` 行高亮；点击后 → `12-ctx-wallpaper-next` 壁纸切到“黎明”。
  - 弹层缓动中间帧仅在宿主测试中验证（`render_full` 起始帧/70ms/终态逐帧不同且可渲染），QMP 截图在 400–600ms 稳定等待后拍摄，未逐毫秒抓帧。
- **静态门禁**：`aurora.py check` **57 ok / 0 FAIL**（日志 `.scratch/check797.log`）；`check-doc-numbers` 在宿主测试 29→34 后先红（`host_tests=1301 实际=1306`），同步 `BASELINE.md` 与 `baseline-snapshot.json` 后全绿。

## 产物

- 修改：`crates/aui-desktop/src/lib.rs`、`crates/aui-desktop/src/paint.rs`、`crates/aui-desktop/src/tests.rs`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`。
- 新增：`docs/adr/ADR-797-参考开源GUI实现改进自研AUI桌面.md`、`.scratch/refs/*`（调研原始文件，不提交）、`.scratch/run797_interact.py`、`.scratch/qmp797_desk.py`、12 张 `desk797-*.png`、`.scratch/desk797-serial.txt`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`（desktop-ui 档，38,596,488 B）、`build/release/Aurora-OS-beta-20261222-desktop-ui.iso`（42,559,488 B）。

## 未做 / 诚实边界

- 未引入 LVGL / Slint / egui / SerenityOS / embedded-graphics 依赖或代码复制，只借鉴机制并用仓库原生 Rust `no_std` 实现；未实现 GPU 加速、局部合成器多线程、控件无障碍树。
- 悬停仅覆盖本轮列出的可交互控件；拖动窗口时不做吸附/分屏，双击判定固定 400ms/6px，未实现三击、标题栏右键系统菜单。
- 弹层缓动是顶部向下揭示裁剪，不是缩放/透明度合成；没有后台重绘线程与按需重绘调度器（仍由内核事件循环按 `Update` 提交脏区）。
- 文件管理器与终端仍是进程内演示模型，未接 VFS/真实 shell；窗口缩放、图标拖动、多桌面、剪贴板、中文输入法仍未实现或未验证；默认档 ktests/全量 QEMU 判定矩阵、真机 0/51、ISO 未签名仍未验证。
- AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。