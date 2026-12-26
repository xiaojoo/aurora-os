# ADR-830: AUI 圆角子采样抗锯齿（8×8 覆盖率积分）

状态：已采纳（2026-12-24，ADR-828 后同日继；用户反馈终端 tab 圆角「不够圆滑」）

## 背景

用户贴出终端 tab 栏的放大截图：活动 tab 顶部圆角与底部外突圆角仍可见阶梯感。核对实现：

- `RoundSdf::cov`（`crates/aui-desktop/src/paint.rs`）只取像素中心一个点的 1/8 像素 SDF 距离，再经 `cov8` 线性映射成 0..255 的 **8 级**覆盖率（步进 32）。8px 小半径圆弧每个边界像素的覆盖率量化很粗，且圆弧边界像素的亮度沿弧不单调（实测顶角 8×8 内只有 9 个边界像素、4 种中间灰度）。
- `fill_flare_corner` 同样用像素中心单点 `isqrt` 距离 + `cov8`，外突圆角边界只有 4..5 种中间灰度、存在相邻行覆盖率回跳。

## 决策

### 1. `RoundSdf` 升级到 1/16 像素精度 + 8×8 子采样

- `RoundSdf::new` 的几何字段改为 `8 * 坐标`（`rrect_sd8` 内用 `x0+x1` 组两倍圆心，因此距离结果恰为 1/16 像素单位），`radq = 8 * rad`。
- `RoundSdf::cov(x, y)`：
  1. 取像素几何中心 `(16x+8, 16y+8)` 的 SDF 值 `sd16`；
  2. `sd16 >= 12` 整格在外返回 0，`sd16 <= -12` 整格在内返回 255（像素半对角线 0.707px ≈ 11.3/16，留 12 安全裕量）；
  3. 只有跨越圆弧边界的像素才把像素切成 8×8 个 1/8 像素小格，取每格中心 `(16x+2sx+1, 16y+2sy+1)`（1/16 像素单位，奇数偏移，不会落在整数边界的 `sd=0` 上造成直边掉覆盖率），统计 `rrect_sd8(...) < 0` 的子样本数 `hit`，覆盖率 `((hit*255 + 32)/64) as u8` —— 共 65 级。
- 加 `#[inline(never)]`，避免子采样循环把绘制热路径的栈帧撑大。

### 2. `fill_flare_corner` 同样做 8×8 子采样

- 圆心/半径/采样点都改用 1/16 像素单位：`cx16 = 16 * x_edge`（左角圆心在方块左侧 `x0`，右角在 `x_edge+rad`）、`r16 = 16 * rad`、像素中心 `(16x+8, 16y+8)`。
- 中心快速判定：`sd16 <= -12` 整格在圆内（外突覆盖 0），`sd16 >= 12` 整格外（满铺 255）；边界像素取 8×8 子格中心统计落在圆外（`dx² + dy² > r²`）的样本数 `out`，`cov = ((out*255 + 32)/64) as u8`。
- 加 `#[inline(never)]`。所有改动零浮点、零堆、零 unsafe，直接提升通用 `fill_round` / `blend_round` / `round_rect` / `stroke_round` 以及终端外突圆角的边缘质量。

### 3. 负样本与读数（`crates/aui-desktop/src/tests.rs`）

- 新增 `terminal_tab_round_corners_have_supersampled_aa_levels`：
  - 活动 tab 左上 8×8 区域统计栏底 `#1A1A1A` 与 tab 底 `#0C0C0C` 之间的 R 通道中间像素数/灰度级数：要求 `top_partial >= 10` 且 `top_distinct >= 5`。旧实现实测为 **9 个边界像素、4 种灰度**（会红）；新实现实测 **11 个边界像素、5 种灰度**且覆盖率沿弧单调推进。
  - 左下外突 8×8 区域同样要求 `bot_partial >= 8` 且 `bot_distinct >= 5`（旧实现 5 种灰度但有回跳，新实现出现 `0x0D` 等中间过渡且单调）。
- 像素网格对照（实拍 `term828-01-initial.png` 顶角，行 216..223）：
  `1A 1A 1A 1A 17 11 0E 0C` / `1A 1A 19 11 0C …` / `1A 19 0F 0C …` / `1A 11 0C …` / `17 0C …` / `11 0C …` / `0E 0C …` / `0C …`；
  旧实现首行是 `16 11 0E`（0.71→0.64 回跳）且第二行缺 `19` 的薄覆盖率样本。
- 首次实现曾把 `RoundSdf` 字段误写成 `16 * 坐标`（导致几何比像素坐标大一倍、直边像素出现 1/8 覆盖率缺口），被 `stroke_round_ring_is_antialiased_and_keeps_interior`、`fill_round_has_analytic_corner_aa_with_hard_negative` 等既有测试当场打红（中心/直边期望色变成 `FFDFDFDF`），修正为 `8 * 坐标` 后全部恢复。

## 验证

- `cargo test -p aui-desktop`：**130 passed / 0 failed**（含并行会话新增用例；本轮 +1 新用例），仅存量警告（`aui-text`、`aui-calc` 及并行会话 tests 警告），本轮新增代码零警告。
- 内核构建：`--features live-iso,desktop-ui`，ELF 49,223,960 B sha256 `0de6c2aefd6fe33b3b8bd0195452f8359402194df262ebeb90797579f1375025`；ISO `/root/Aurora-OS-beta-20261224-term-aa.iso` 53,188,608 B sha256 `49e02aada93c71b26dc66bb4974c27eef265f93e6cd944bb036b30082b1f9862`（当前共享工作树含并行会话改动）。
- QEMU/OVMF 1280×800 实拍 14 张 `term828-*`（`has_ready True`、`panic False`）：初始/输出/悬停三点/2·3·4 tab/切换/拖选/右键菜单/复制粘贴/关闭 tab 全流程通过；4× 放大 `term828-01-zoom.png` 与 10× 放大 `term828-01-corner-zoom.png` 核对顶角与底部外突圆角过渡连续。
- 栈帧（`frame_one.py`）：`desktop_ui_loop` **27,400 B**、`Desktop::new` **31,848 B**（较 ADR-828 的 27,000/31,448 增加 400/400 B；当前共享树含并行会话改动，增量不全部归因本轮绘制，已对 `cov`/`fill_flare_corner` 标 `#[inline(never)]`，读数未再变化）。
- 基线快照 `docs/baseline-snapshot.json` 已重生（tests=1455, fuzz=6, checks=56）。`tools/aurora.py check` **55 ok / 1 FAIL**：`check-module-interfaces` 报 `sched.public_api` 缺 `cpu_of/slot_of/gidx`，属并行会话改动，与 `aui-desktop` 无关，本轮未触碰。

## 边界

- 仅提升边缘覆盖率精度，圆角半径保持 8px（顶角与外突圆角一致）；不引入浮点/SIMD/GPU。
- 8×8 子采样只作用于跨圆弧边界像素，整格内/外用像素中心 SDF 快速判定；`#[inline(never)]` 增加调用开销，未做逐帧耗时基准。
- 未跑桌面档 ktests、全量判定表、Miri、fuzz；真机 M7 未验证；未新增 syscall / 堆 / unsafe / 浮点 / 锁；未提交（共享工作区并行会话改动交织）；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。