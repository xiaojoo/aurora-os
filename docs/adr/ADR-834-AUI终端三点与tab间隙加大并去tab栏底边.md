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