# ADR-834: AUI 终端三点与 tab 间隙加大、取消 tab 栏底部分隔边框

状态：已采纳（2026-12-25，ADR-830 后同日继；用户红圈标出三点紧贴 tab 图标、以及 tab 栏下方横线，要求「三个点与tab间隙大一点；tab下面这个边框不要了」）

## 背景

- ADR-828 把红黄绿三点并入 tab 栏左端后，`TERM_DOT_FIRST_X=6`、三点直径 10、步长 13，绿点可见右缘在 `strip.x+42`；`TERM_TAB_LEFT=46`，tab 从 `strip.x+46` 起，三点到 tab 只有 4px 间隙，视觉上紧贴 tab 图标。
- `paint_term_tabs` 在 `strip.origin.y + TERM_TAB_H - 1` 铺了一行 `C_TERM_TAB_LINE=#2A2A2A` 1px 分隔线；用户在第二张截图中红圈圈出 tab 栏底与正文首行之间的这条横线，要求去掉。

## 决策

### 1. 三点左移 + tab 槽右移，间隙 4px → 10px（`crates/aui-desktop/src/lib.rs`）

- 新增 `pub const TERM_TAB_DOT_LEFT: u16 = 2`（终端三点首点左端离 tab 栏左缘 2px），原 `TERM_DOT_FIRST_X=6` 保留给编辑器菜单栏三点继续使用，避免影响编辑器标题栏布局。
- `caption_btn_rect` Terminal 分支改用 `TERM_TAB_DOT_LEFT`：三点圆心 x 为 `strip.x+7 / +20 / +33`，可见范围 `strip.x+2 .. strip.x+38`。
- `TERM_TAB_LEFT` 46 → 48：tab 槽从 `strip.x+48` 起，与绿点右缘间距 = `48 - 38 = 10px`（原来 `46 - 42 = 4px`）。
- `term_tab_slot_w` 公式不变：默认 518 宽可用 `518 - (48+8+28+4) = 430`，1/2 tab 槽 160（宽 158）、3 tab 槽 143（宽 141）、4 tab 槽 107（宽 105）。为了 4 tab（宽 105）标题仍完整，`paint_term_tabs` 收紧 tab 内边距：图标 x 偏移 3→2、标题起点 `ic.x+12+1`（原 +2），标题起点 `r.x+15`，4 tab 时标题可用宽 75px = `aurora@os` 实测宽，实拍四个标题与 `×` 均完整。

### 2. 去掉 tab 栏底 1px 分隔线（`crates/aui-desktop/src/paint.rs`）

- 删除 `paint_term_tabs` 开头绘制 `C_TERM_TAB_LINE` 的 3 行（`if strip.h.0 >= 4 { ... fill_rect(... C_TERM_TAB_LINE) }`），并删除不再使用的 `C_TERM_TAB_LINE` 常量。
- 栏底最后一行保持栏底色 `#1A1A1A`，活动 tab 仍以 `#0C0C0C` 与正文连成一片，两侧外突圆角（ADR-826/830）直接落在栏底色上；正文顶边直接接栏底色，不再有 `#2A2A2A` 横线。

### 3. 测试（`crates/aui-desktop/src/tests.rs`）

- 导入 `TERM_TAB_DOT_LEFT`、`TERM_DOT_PITCH`，`window_caption_hover_and_close_min_max` 的终端关闭点中心期望改用 `TERM_TAB_DOT_LEFT`。
- `terminal_header_merges_dots_into_tab_row_and_removes_top_gap` 增加：
  - 几何断言 `tab0.x >= dots_right + 10`（`dots_right = strip.x + TERM_TAB_DOT_LEFT + 2*TERM_DOT_PITCH + TERM_DOT`，即间隙至少 10px）；
  - 像素断言 `(strip.x+10, strip.y+TERM_TAB_H-1) == #1A1A1A`（旧分隔线为 `#2A2A2A`，变异会红）；
  - 间隙像素 `(tab0.x-1, tab0.y+tab0.h/2) == #1A1A1A`（三点与 tab 之间露出栏底色）。
- `terminal_active_tab_bottom_has_outward_flare_corners` 的 4 tab 宽度阈值由 106 调为 105，其余标题末墨迹扫描（`ink_max >= r.x+88`）继续通过。

## 验证

- `cargo test -p aui-desktop`：**135 passed / 0 failed**（含并行会话新增用例；本轮更新 2 个既有用例的断言，未新增测试函数），本轮新增代码零警告。
- 内核构建：`--features live-iso,desktop-ui`，ELF 49,592,424 B sha256 `bfbed1dccccf916ad61856b1808e756efbb75d916ede345f5a6cf8a4f99cda14`；ISO `/root/Aurora-OS-beta-20261224-term-gap.iso` 53,557,248 B sha256 `935923f305c6680c0a5ff81f74c8b9f13e50aa319ef0eba8b991d0d9f43615b6`（当前共享工作树含并行会话改动）。
- QEMU/OVMF 1280×800 实拍 14 张 `term831-*`（`ready 3.80s`、`has_ready True`、`panic False`）：初始窗口三点与活动 tab 之间可见 10px 栏底色间隙、tab 栏底与首行之间无横线；悬停三点显示 `×/−/□`；2/3/4 tab 标题完整、`+` 仍可点（新槽宽下脚本按旧坐标附近点击命中）；4 tab 切换、拖选/右键菜单/复制粘贴、关闭 tab 全部通过。4× 放大 `term831-01-zoom.png`、3× `term831-06-zoom.png` 核对。
- 基线快照 `docs/baseline-snapshot.json` 已重生（tests=1459, fuzz=6, checks=56）；`python tools/aurora.py check` **56/56 ok**（并行会话修复合入后复跑）。
- 栈帧：`frame_one.py` 当前读数 `desktop_ui_loop` 7,000 B / `Desktop::new` 7,496 B（共享树含并行指针/任务监视器改动，函数内联布局变化明显，不与 ADR-830 的 27,400/31,848 直接横比）。

## 边界

- tab 槽宽随起点右移略收窄（4 tab 105px、标题刚好完整），若字号增大或标题变长会被裁；未做省略号。
- 去掉的是 tab 栏与正文之间的整宽 1px 分隔线；窗口外框 focus 蓝边与活动 tab 外突圆角未改。
- 未跑桌面档 ktests、全量判定表、Miri、fuzz；真机 M7 未验证；未新增 syscall / 堆 / unsafe / 浮点 / 锁；未提交（共享工作区并行会话改动交织）；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。

- 未跑桌面档 ktests、全量判定表、Miri、fuzz；真机 M7 未验证；未新增 syscall / 堆 / unsafe / 浮点 / 锁；未提交（共享工作区并行会话改动交织）；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。
## 补记（2026-12-27）：终端 tab 图标与关闭 X 的左右内边距

用户附深色终端 2-tab 局部截图指出：活动 tab 胶囊里的 Terminal 图标紧贴左圆角，右侧关闭 `×` 也贴着右圆角，要求图标左侧和 X 右侧都留出间隙。

- **几何常量**（`crates/aui-desktop/src/lib.rs`）：新增 `TERM_TAB_ICON_INSET=8`、`TERM_TAB_ICON_GAP=4`、`TERM_TAB_CLOSE_RIGHT=5`、`TERM_TAB_TITLE_CLOSE_GAP=2`；新增 `term_tab_icon_rect(i)`（12×12）与 `term_tab_title_x(i)`，`term_tab_close_rect(i)` 右缘改为距 tab 右缘 5px。12px 图标框内 24 网格外框再内缩 1px，因此视觉左留白约 8px；关闭 9px 字形在 12px 命中框内居中并再内缩，视觉右留白 8px。
- **绘制**（`crates/aui-desktop/src/paint.rs`）：`paint_term_tabs` 改用上述几何方法，标题右界为 `cr.x - TERM_TAB_TITLE_CLOSE_GAP`；新增 `draw_text_ellipsis`：放得下画完整标题，放不下按像素宽度截断前缀并拼 `...`，保证省略号不进入 X 的安全间隙。4-tab（默认 520 宽，tab 宽 100）由「完整 aurora@os」改为「aurora...」，X 始终完整且左右内边距不变；3-tab（宽 134）仍完整。
- **测试**：新增 `terminal_tab_icon_and_close_have_balanced_horizontal_insets`（逐像素扫描默认 1-tab：图标首墨迹距胶囊左缘 >=8px、图标与标题空白列 >=4px、X 末墨迹距胶囊右缘 >=8px，并用绝对像素阈值而非常量防止变异自洽）；更新 `terminal_tabs_input_follows_content_and_multi_tab` 的 4-tab 段：验证 3-tab 宽 134、4-tab 宽 100仍保持图标/X 内边距、标题区有墨迹且不越过裁剪右界进入安全间隙。`cargo test -p aui-desktop --lib --offline` **225 passed / 0 failed**（`build/tab-insets-tests-default.log`）；`--no-default-features --offline` **205 passed / 0 failed**（`build/tab-insets-tests-nodefault-final.log`）；tab 定向 4 条全绿（`build/tab-insets-restored-nodefault.log`）。
- **变异证红并还原**（`build/tab-insets-mutation-*.log`）：① `TERM_TAB_ICON_INSET 8→1` → 失败「图标距胶囊左缘留白不足：1px（要求 >= 8px）」；② `TERM_TAB_ICON_GAP 4→0` → 失败「图标与标题之间留白不足：1px（要求 >= 4px）」；③ `TERM_TAB_CLOSE_RIGHT 5→1` → 失败「关闭 X 距胶囊右缘留白不足：4px（要求 >= 8px）」。首版测试用变异后的常量做阈值导致 M1 仍绿，改为绝对像素阈值后三条均红。
- **镜像/ISO 与 QEMU 实拍**：隔离 `CARGO_TARGET_DIR=build/target-icondrag` 构建 `desktop-ui,ps2-kbd` 内核 **54,105,272 B** sha256 `749c11a2ef4fd7e11a1bb58df4192907b5508a2e470b0bd85159009db163704d`（`build/aurora-tabinsets-kernel.bin`，`build/tab-insets-kernel.log`）；`.scratch/make_iso_pycdlib_tab_insets_r32.py` 生成 `build/release/Aurora-OS-beta-20261227-tab-insets-r32.iso` **57,753,600 B** sha256 `db0febb08b393e38ae0888472ddbb242c09818ef72a81ffb438676d961aa1e2e`（`build/iso-tab-insets.log`）。`.scratch/qmp_tab_insets_r32.py` 从 ISO 以 OVMF 启动（独立端口 4662/6029）：`READY True`、`has_ready True`、`has_panic False`（`build/qmp-tab-insets.log`、`build/serial-tabinsets-iso.log`）；深色终端（右键→设置→深色→Esc）实拍 `tabinsets-0-terminal-2tabs-dark.png`、`tabinsets-1-terminal-4tabs-dark.png` 及 3× 局部 `tabinsets-0-zoom.png`、`tabinsets-1-zoom.png`。
- **像素量测（r32 ISO 实拍）**：2-tab 活动胶囊 x=632..789，图标墨迹 640..651 → 左留白 **8px**，标题 656..729 → 图标-标题间隙 **4px**，X 墨迹 775..781 → 右留白 **8px**；4-tab 活动胶囊 x=778..877（宽 100），图标 786..797 → 左 8px，标题从 802 起显示 `aurora...`，X 863..869 → 右 8px。
- **门禁与边界**：共享树基线重生 `tests=1690 fuzz=6 checks=56`，`docs/BASELINE.md` 的 `host_tests` 标记 1685→1690（含本轮新增 1 条）；`python tools/aurora.py check` **56/56 ok / 0 fail**（`build/tab-insets-check.log`）；未改 `aui-music`。4-tab 省略中间字符属有意行为；更窄窗口/更多 tab 未验证；未跑全量判定矩阵、Miri、fuzz、真机 M7；共享工作区混有并行改动，未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## 补记（2026-12-27）：终端 tab 关闭 X 的悬停框放大

用户附深色终端 2-tab 截图，红圈标出活动 tab 关闭 `×` 的 hover 背景，要求「这个 x 的 hover 加大一点」。

- **几何**（`crates/aui-desktop/src/lib.rs`）：新增 `TERM_TAB_CLOSE_HOVER=18`、`TERM_TAB_CLOSE_RADIUS=6`，`TERM_TAB_CLOSE_RIGHT` 5→2；`term_tab_close_rect(i)` 尺寸由固定 12 改为 `TERM_TAB_CLOSE_HOVER.min(r.w).min(r.h)`，仍靠右并垂直居中。`crates/aui-desktop/src/paint.rs` 的 `paint_term_tabs` 把 hover 背景改为 `fill_round(cr, TERM_TAB_CLOSE_RADIUS.min(cr.w/2), pal.close_hover)`；9×9 关闭字形仍在框内居中，视觉位置不变（旧框右缘 `w-5`、字形起点 `w-16`；新框右缘 `w-2`、字形起点仍 `w-16`）。即 hover 背景左右各外扩 3px，X 墨迹距胶囊右缘仍 8px，hover 背景右缘距胶囊右缘 2px；图标左留白 8px、图标-标题间隙 4px 未改，调色板未改（深色 `#37373D`、浅色 `#D9DDE4`）。
- **测试**（`crates/aui-desktop/src/tests.rs`）：`terminal_tab_icon_and_close_have_balanced_horizontal_insets` 增加 `cr.w/cr.h == TERM_TAB_CLOSE_HOVER` 断言；新增 `terminal_tab_close_hover_background_is_enlarged`（移到 `cr` 中心触发 hover，断言 `hover_is(cr)`；2-tab 中心行旧 12px 框覆盖不到的 `r.right-4` 与 `r.right-19` 已铺浅色 hover `#D9DDE4`，`r.right-2` 仍胶囊白底；中心列统计 hover 底色行数 >=14）。定向 `terminal_tab` 5 passed（`build/tab-hover-targeted.log`），全量默认 **227 passed**（`build/tab-hover-tests-default.log`），`--no-default-features` **206 passed**（`build/tab-hover-tests-nodefault.log`）。变异 `TERM_TAB_CLOSE_HOVER 18→12` 精确红于「hover 背景左缘应比旧 12px 框外扩 3px」（`build/tab-hover-mutation-size.log`），已还原 18。
- **镜像/ISO 与 QEMU 实拍**：隔离 `CARGO_TARGET_DIR=build/target-icondrag` 构建 `desktop-ui,ps2-kbd` 内核 **54,272,200 B** sha256 `a36dc36f236a4213525c0643de92adf40262ea18c7993583953534c06322bbf8`（`build/aurora-tabhover-kernel.bin`，`build/tab-hover-kernel.log`）；`.scratch/make_iso_pycdlib_tabhover_r33.py` 生成 `build/release/Aurora-OS-beta-20261227-tab-hover-r33.iso` **57,921,536 B** sha256 `082db4fe797b3d0b52ae2ae020597b525477e8c42a0eecb0742536ee15a87328`（`build/iso-tabhover.log`）。`.scratch/qmp_tabhover_r33.py` 从 ISO 以 OVMF 启动（独立端口 4663/6030）：`READY True`、`has_ready True`、`has_panic False`（`build/qmp-tabhover.log`、`build/serial-tabhover-iso.log`）；深色终端实拍 `.scratch/tabhover-0-terminal-2tabs-dark-hover.png`、`tabhover-1-terminal-4tabs-dark-hover.png`、`tabhover-2-terminal-4tabs-dark-nohover.png` 及 4× 局部 `tabhover-*-zoom.png`。
- **像素量测**（`.scratch/measure_tabhover_r33.py`）：深色 hover 底色 `#37373D` 在 2-tab 实拍 bbox (770,221)-(787,238) **18×18**、4-tab bbox (858,221)-(875,238) **18×18**（各 206 像素，圆角削角）；移开后同区域 0 像素。
- **边界**：只放大关闭 X 的命中/悬停框，不改字形大小与位置、不改浅/深配色；3-tab 及更窄窗口/更多 tab 的 hover 未逐一实拍（2/4-tab 已拍）；共享工作区混有并行会话改动（本轮全量计数含并行 §45），未提交；AOCI 索引未更新（AOCI MCP 工具不可用）。


## 补记（2026-12-27）：终端 `+` 新建按钮压矮到不超出 tab 顶缘

用户附浅色独立终端局部截图（红圈标出活动 tab 右侧悬停的 `+`）：hover 胶囊顶部超出 tab 顶缘，要求「顶部不要超出 tab 的顶部，做成矮一点」。

- **几何**（`crates/aui-desktop/src/lib.rs`）：新增 `TERM_NEW_TAB_BTN_W=26`、`TERM_NEW_TAB_BTN_H=24`，`term_new_tab_rect()` 由 26×26 改为 26×24，宽与中心位置不变；tab 栏高 34，24px 居中后 y=strip.y+5 与 tab 顶缘（`term_tab_rect` y=`strip.y+5`）齐平，底缘 strip.y+29 仍在 tab 底缘 strip.y+34 之上，`+` 字形仍按 rect 中心绘制（中心 y=strip.y+17 不变）。`crates/aui-desktop/src/paint.rs` 沿用 `fill_round(pr, 6, pal.tab_hover)`，不改配色深浅（浅 `#E4E7EC`、深 `#2D2D2D`）与点击命中语义。
- **测试**（`crates/aui-desktop/src/tests.rs`）：新增 `terminal_new_tab_button_is_shorter_and_fits_under_tab_top`（框为 26×24、顶缘=`tab.origin.y`、底缘不超 tab 底、中心不变；移到中心触发 hover 后，顶缘上一像素为栏底色 `#F2F3F5`、顶缘与底缘直边列均为 hover `#E4E7EC`）。定向 1 passed（`build/tab-plus-targeted.log`）；全量默认 **228 passed**（`build/tab-plus-tests-default.log`），`--no-default-features` **207 passed**（`build/tab-plus-tests-nodefault.log`）；变异 `TERM_NEW_TAB_BTN_H 24→26` 精确红于「+ 顶缘应与 tab 顶缘齐平，不得超出 tab 顶部」（`build/tab-plus-mutation-height.log`），已还原 24。
- **镜像/ISO 与 QEMU 实拍**：隔离 `build/target-icondrag` 构建 `desktop-ui,ps2-kbd` 内核 **54,279,616 B** sha256 `84ea1e84d003a9e0bd4d98ed3b1942684b8fc9d674931059389d9472b450d6d4`（`build/aurora-tabplus-kernel.bin`，`build/tab-plus-kernel.log`）；`.scratch/make_iso_pycdlib_tabplus_r34.py` 生成 `build/release/Aurora-OS-beta-20261227-tab-plus-r34.iso` **57,927,680 B** sha256 `71dbf8376843a91710ff5bb4be926bf9916815c9cba6b81641f096929d8b72ce`（`build/iso-tabplus.log`）。`.scratch/qmp_tabplus_r34.py` 从 ISO 以 OVMF 启动（独立端口 4664/6031）：`READY True`、`has_ready True`、`has_panic False`（`build/qmp-tabplus.log`、`build/serial-tabplus-iso.log`）；实拍浅色单 tab hover/no-hover 与深色 hover `.scratch/tabplus-0-terminal-light-plus-hover.png`、`tabplus-1-terminal-light-plus-nohover.png`、`tabplus-2-terminal-dark-plus-hover.png` 及 6× 局部 `tabplus-*-zoom.png`。
- **像素量测**（`.scratch/zoom_tabplus_r34.py`）：浅色 hover 底色 `#E4E7EC` bbox (636,216)-(661,239) **26×24**（488 像素），深色 `#2D2D2D` 同 bbox 26×24（521 像素）；浅色活动 tab 顶缘白色始于 y=216，与 hover 顶缘 y=216 齐平；移开后同区域 0 像素。
- **门禁**：共享树基线重生 `tests=1693 fuzz=6 checks=56`（含并行新增用例），`python tools/aurora.py check` **56/56 ok / 0 fail**（`build/tab-plus-check.log`）。
- **边界**：只改独立终端 `+` 按钮命中/悬停框高度，不改宽度、`+` 字形中心、图标/关闭按钮及编辑器内嵌终端按钮；颜色、圆角与文案未改；共享工作区混有并行 §47 改动（本轮顺延 §48），未提交；未跑完整判定表/Miri/fuzz/真机 M7；AOCI 索引未更新（AOCI MCP 工具不可用）。
