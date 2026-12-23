# ADR-804：AUI 桌面比例 UI 字体与真实 SemiBold 字重

状态：已采纳（2026-12-23；用户要求“字体还不够，继续优化”，在 ADR-803 的视觉重做上继续替换桌面文字体系；`aui-text` **67 passed**、`aui-desktop` **41 passed**、`aui-render` **61 passed**，`aui-desktop` clippy 零告警，`aurora.py check` **57/57 ok**，`live-iso,desktop-ui` 内核与桌面 ISO 重建，OVMF/KVM QMP 9 张截图复验；未改 syscall ABI、锁序、`mm`/`sched`/`trap`，未引入新依赖/堆/`unsafe`/浮点）

- 范围：新增 `tools/gen_aui_ui_font.py`、`crates/aui-text/assets/aui_ui_font.bin`、`crates/aui-text/src/aui_font.rs`；修改 `crates/aui-text/src/lib.rs`、`crates/aui-desktop/src/paint.rs`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`
- 关联：ADR-470（16 行 4-bit 字形）、ADR-561（Noto Sans SC OFL 来源）、ADR-599（比例字距）、ADR-801（图标 AA / 软阴影）、ADR-802（大字号双线性 AA）、ADR-803（Fluent 2 / Win11 视觉）

## 背景

ADR-803 已完成 Fluent 2 / Windows 11 视觉重做，但文字仍沿用内核控制台字库：

- ASCII 是 DejaVu Sans Mono 8×16 等宽位图，所有拉丁字母/数字占 8px，界面文字偏“终端感”、标题与正文都很宽；
- CJK 是 16×16 Noto Sans SC 位图，字号偏大，而且生成器按每个字的 bbox 单独垂直居中，字符间基线与重心不完全一致；
- 没有真正的 SemiBold 字重，`draw_text_semi` 用 `x+1` 二次半透明描边伪造，标题发虚、边缘发胖；
- 旧宽字表只覆盖汉字与少量符号，没有 `，。、；：？！“”‘’…` 等中文标点和排版符号；`glyph_char` 把 `— … “ ”` 映射成 ASCII 替代字符；
- `draw_text_scaled_aa` 使用字形固定框与边缘钳制，对比例字形没有左偏/推进宽概念。

## 决策

1. **独立 AUI 比例字体资源**（不改内核控制台字库）：
   - 新增 `tools/gen_aui_ui_font.py`，从 `Noto Sans SC Variable`（OFL-1.1）在 `14px` 字号、基线 `12` 下栅格化：
     - Regular 权重 **450**（深色背景略加光学重量），SemiBold 权重 **600**；
     - 每像素 4-bit alpha、16 行、固定基线；两档字重共用同一份 advance（以 Regular 度量源），布局宽度不随字重抖动；
     - 每字形记录 131 字节：16 行 `u64`（LE，第 c 列在 `60 - 4*c`）+ `left: i8`（含 SemiBold `-1px` overhang）+ `width: u8` + `advance: u8`；
     - 覆盖 **3900 字形**：ASCII 95 + 非 ASCII 3805（原 `WIDE_UI_CP` 3777 并集 `EXTRA_SYMBOLS`，补入 28 个旧表缺失的中文标点/排版符号：`，。、；：？！“”‘’（）【】《》「」『』…—–·～¥！．` 等）；
     - 二进制头 16 字节（magic `AUIF`、版本、字号、行高、字重数、字形数、记录长）+ 非 ASCII 码点表 `u32` + 两档字形记录，共 **1,037,036 字节**；
     - 生成 `crates/aui-text/src/aui_font.rs` 仅保留 `include_bytes!("../assets/aui_ui_font.bin")` 与小常量，不把 TTF 或巨大 Rust 表编入源码。
   - `aui-text` 新增：
     - `FontWeight::{Regular, SemiBold}`；
     - `GlyphRows::Ui(&'static [u8])` 与 `left()/advance()`；`width()/height()/alpha()` 对三套字形统一；
     - `ui_glyph(c, weight)`：ASCII 走 95 项直接索引，非 ASCII 对二进制码点表二分查找；
     - 旧 `glyph_rows` / `FONT_UI` / `FONT_UI_WIDE` 保持不动，内核 `fbcon` 与 `aui-render` 旧路径零回归。
2. **`aui-desktop` 文字绘制切换**：
   - `paint.rs` 改用 `ui_glyph` 与 `FontWeight`；`text_w` / `draw_text_right` / `draw_text_center` / 搜索框/重命名光标等宽度全部按比例 advance 计算；
   - `scale == 1`：按 `cx + left + col` 绘制并兼容负左偏（SemiBold overhang），推进按 `advance()`，白色像素连续段仍合并为 `blend_span`；
   - 新增 `resolve_glyph`：优先直接查真实字形（`— … “ ” × ÷ − · ° →` 不再被强转 ASCII），仅缺字时回退旧 `glyph_char` 映射；未知 CJK 推进宽回退 14px；
   - `scale > 1` 双线性采样改为按 `advance × scale` 输出、以 `left` 做局部字形坐标平移、字形位图外按 0 采样（不再把边缘像素钳制延伸造成鬼影）；时钟 `00:00`、开机/登录 `2×` 大标题保持平滑；
   - `draw_text_semi` 改为单次绘制 `FontWeight::SemiBold`，删除旧的 `x+1` 二次描边假粗体。
3. **测试与证红**：
   - `aui-text` 新增 3 个用例：ASCII/CJK/中文标点覆盖、`i < W/m` 比例推进、两档字重真实像素差且 advance 一致、4-bit 中间覆盖率；`aui-text` 64→**67 passed**；
   - `aui-desktop` 既有 41 个用例（含 `scaled_text_bilinear_has_no_edge_ghost_and_keeps_gradient`、`partial_dirty_redraw_matches_full_render_after_interactions`）全部通过；
   - `aui-desktop` clippy 零告警（删掉未使用的 `char_w`、修 `manual_range_contains`）。

## 判据与读数（2026-12-23）

- **宿主测试**：`cargo test -p aui-text` **67 passed / 0 failed**；`cargo test -p aui-desktop` **41 passed / 0 failed**；`cargo test -p aui-render` **61 passed / 0 failed**；`cargo clippy -p aui-desktop --all-targets --no-deps` 对 `aui-desktop` 零告警（`aui-calc` 1 条既有依赖告警未动）。
- **基线 / 静态门禁**：`docs/BASELINE.md` host_tests 1314→**1317**，`gen_baseline_snapshot.py --write` 重生 `docs/baseline-snapshot.json`；`PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python3 tools/aurora.py check` **57/57 ok、0 FAIL**（`.scratch/check804.log`）。
- **内核与镜像**：`cargo build --target x86_64-unknown-none -p aurora-kernel --features live-iso,desktop-ui` 成功，ELF **43,716,056 B** sha256 `f3f1396c161bde051df86ed23922a9f3d4e77dde41f378ee61a4e3b4dd5de06a`；`xorriso` 打包 `build/release/Aurora-OS-beta-20261223-desktop-ui.iso` **47,679,488 B** sha256 `d8018fec3f0f29f25da8d7b439b440bade23eeeea909b7d1815c059879bb5268`（覆盖同路径 ADR-803 旧版）。
- **QEMU / QMP 实测**（WSL，q35 / OVMF / KVM / 4 核 / 2 GiB，`-vnc :97`，脚本 `.scratch/qmp803_desk.py` + `.scratch/run803_interact.py`，9 张 `.scratch/desk803-01..09.png`）：
  - 约 **3.60 s** 出现 `desktop-ui: ready`，四条串口锚点齐全，无 panic / 无 desktop-ui 错误行。
  - `01-desktop`：Files 窗口标题、导航、列头、文件名与状态栏改比例字体；文件大小/日期列更紧凑，中文/拉丁/数字混排基线一致；任务栏 `管理员`、时钟 `00:00` 更接近 Win11 密度。
  - `03-dock-hover-files`：Dock 预览卡标题 `文件` 使用真实 SemiBold，笔画实、无旧双层描边毛边。
  - `04-launcher-open`：搜索框占位 `搜索应用、文件和设置…` 显示真实中文顿号与省略号；18 个应用标签更紧凑且居中。
  - `05-settings-open` / `06-caption-close-hover`：`设置`、`显示与外观`、`桌面壁纸`、`外观` 标题为真实 SemiBold；`从图片库选择一张图片作为桌面背景` 等说明文字完整可读；关闭按钮悬停 `#C42B1C`、关闭后无残影。
  - `08-context-hover-display` / `09-context-closed`：右键菜单 9 项中文紧密排布无截断，Acrylic 底/悬停/圆角保持 ADR-803 效果，Esc 关闭无残留。

## 产物

- 新增：`tools/gen_aui_ui_font.py`、`crates/aui-text/assets/aui_ui_font.bin`（1,037,036 B）、`crates/aui-text/src/aui_font.rs`、`docs/adr/ADR-804-AUI比例UI字体与真实SemiBold.md`、`.scratch/check804.log`。
- 修改：`crates/aui-text/src/lib.rs`、`crates/aui-desktop/src/paint.rs`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/adr/INDEX.md`、`BACKLOG.md`、`docs/design/AUI方案-图形栈与界面框架详细文档-整理稿.md`。
- 重建产物：`target/x86_64-unknown-none/debug/aurora-kernel`、`build/release/Aurora-OS-beta-20261223-desktop-ui.iso`；QMP 截图覆盖 `.scratch/desk803-01..09.png`。

## 未做 / 诚实边界

- 仍是 14px 4-bit 灰度位图（无 FreeType 运行时矢量光栅化、无 ClearType 亚像素 LCD 滤波），在 1× 1280×800 上接近 Windows 11 的中文界面密度，但不宣称逐像素等价；2× 放大仍靠现有双线性采样，不是 SDF 字体。
- 字体资产由生成机上的 `C:\Windows\Fonts\NotoSansSC-VF.ttf` 在构建前栅格化产出，仓库只提交派生位图与生成器，不提交 TTF；重新生成需本机有 Noto Sans SC 与 Pillow，生成器 `--check` 可核对资产一致性但未接入 `aurora.py check`（新增门禁另行 ADR）。
- 仅补入 28 个常用中文标点/排版符号；Emoji、复杂组合字符、阿拉伯/天城等整形不在范围内；缺字仍回退旧映射或按 8/14px 推位。
- 内核控制台 `fbcon` 与 `aui-render` 仍使用旧 8×16 / 16×16 等宽表，本轮只切换 `aui-desktop` 桌面 UI 字体。
- 仅验证 QEMU/OVMF/KVM 1280×800 稳定态 9 张截图的交互路径；默认档 ktests、全量 QEMU 判定矩阵、Miri/CI、VMware、真机 M7（0/51）、ISO 签名均未复跑/未验证；AOCI 索引未更新（本会话 MCP 不可用）。