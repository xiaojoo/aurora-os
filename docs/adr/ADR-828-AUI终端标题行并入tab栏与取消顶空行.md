# ADR-828: AUI 终端标题行并入 tab 栏与取消顶空行

状态：已采纳（2026-12-24，ADR-826 后同日继；用户圈出终端顶部独立标题行与 tab 栏下方空白带，要求三点放到 tab 左边、标题不单独一行、取消空行）

## 背景

ADR-823/826 交付的 AUI 终端仍沿用通用窗口外框：`content_rect(Terminal)` 从 `WINDOW_TITLEBAR_H=38` 以下起算，窗口顶部是独立标题栏（左侧红黄绿三点 + 居中「终端 — aurora@os」），tab 栏从标题栏下方才开始；且 `term_lines_area` 顶部另有 6px 内边距，tab 栏底分隔线与正文首行之间出现一条可见空白带。用户附两张截图：图 1 红圈圈住整个独立标题行，要求「这上面三个点 title 不要单独一行，三个点 放到 tab 左边」；图 2 放大红圈圈住 tab 栏底与首行 `aurora@os:~$` 之间的空带，要求「这个空行取消掉」。

## 决策

### 1. 终端不再有独立标题行（`content_rect` / `paint_window_chrome`）

- `lib.rs::content_rect`：`if app == App::Files || app == App::Terminal` 直接返回整窗内区 `(wr.x+1, wr.y+1, w-2, h-2)`。终端与 Files 一样走自定义顶栏，tab 栏顶到窗口内区顶部。
- `paint.rs::paint_window_chrome`：`if app == App::Files || app == App::Terminal { return; }`，终端不再绘制「终端 — aurora@os」标题。
- 默认几何（1280×800，`win_rect=(400,210,520,290)`）：`content_rect(Terminal)=(401,211,518,288)`、`term_tab_strip_rect=(401,211,518,34)`；`term_lines_area=(413,245,494,244)`，由 12 行 / 61 列变为 **15 行 / 61 列**。

### 2. 三点移入 tab 栏左端（`lib.rs` 常量与 `caption_*`）

- 新常量：`TERM_DOT=10`（圆点直径，其余窗口仍 12）、`TERM_DOT_PITCH=13`、`TERM_DOT_FIRST_X=6`、`TERM_TAB_LEFT=46`（三点区 + 间隙后 tab 槽起点相对 `strip.x`）。
- `caption_btn_rect`：style 0 且 `App::Terminal` 返回围绕圆点的 12×12 命中矩形，圆心 `cx = strip.x + TERM_DOT_FIRST_X + TERM_DOT/2 + idx*TERM_DOT_PITCH`（关闭红 412 / 最小化黄 425 / 最大化绿 438），`cy = strip.y + 5 + (TERM_TAB_H-5)/2 = strip.y+19`（与 tab 标题中心同高）。style 1 的右上三键在 Terminal 下也改为在 tab 栏高度内垂直居中。
- `caption_group_hover`：Terminal 分支只认 `x ∈ [wr.x, strip.x+TERM_TAB_LEFT)` 且 `y ∈ [strip.y, strip.y+TERM_TAB_H)`，避免悬停第一个 tab 时误点亮三点区的悬停符号。
- `paint_caption_buttons`：Terminal 圆点按 `TERM_DOT=10` 绘制、悬停符号 7×7（其余窗口仍 12px / 8×8），圆心取 rect 中心而非原固定偏移。

### 3. tab 槽位与命中区适配（`lib.rs` / `paint.rs`）

- `term_tab_slot_w`：`avail = strip.w - (TERM_TAB_LEFT + 8 + TERM_TAB_PLUS_W + 4)`（默认 518→432）；`term_tab_rect` x 基址 `strip.x + TERM_TAB_LEFT + i*slot`、宽 `slot-2`（tab 间隙 4→2px）；`term_tab_close_rect` 14×14→12×12；`term_new_tab_rect` x 基址 `strip.x + TERM_TAB_LEFT + n*slot + 4`。1/2 tab 槽宽 160（tab 宽 158）、3 tab 144（142）、4 tab 108（106）——在 520px 默认窗宽下同时容纳三点区与 4 个完整标题 tab 必须收紧。
- `paint_term_tabs`：tab 内图标 x 偏移 4→3、标题起点 `ic.x+12+2`，关闭 `×` 9px 字形在 12px 命中矩形内居中；活动 tab 外突圆角逻辑（ADR-826）不变，左外突方块位于 `strip.x+38..46`，不与圆点（底到 `strip.y+24`）重叠。
- 新增 `term_header_hit(x,y)` 判断点是否命中任一 tab 关闭× / tab 本体 / `+`；`window_click` 先判三个 caption 按钮，再对 Terminal 把「tab 栏内且未命中 header」视为标题栏可拖窗/双击最大化（清掉 `last_title_click`）；`hover_rect_at` 在 Terminal 下不提前返回 `None`，继续落入 `content_rect` 完成 tab 悬停；`on_right_click_inner` 对 Terminal 改为整个 `content_rect` 内（caption 三键除外）均可弹终端右键菜单。

### 4. 取消 tab 栏下的顶空行（`term_lines_area`）

- `top = c.origin.y + TERM_TAB_H`（原 `+ TERM_TAB_H + 6`），`h = c.h - (TERM_TAB_H + 10)`（原 `+ 16`）；底部 10px 内边距保留。`area.y == strip.y + TERM_TAB_H == strip.bottom`，首行单元格紧贴 tab 栏底边。

### 5. 测试与负样本（`crates/aui-desktop/src/tests.rs`）

- 新增 `terminal_header_merges_dots_into_tab_row_and_removes_top_gap`：断言 `content_rect.y == wr.y+1`、`strip.y == wr.y+1`、`area.y == strip.y + TERM_TAB_H`；三点中心 y 相同且整体位于 tab0 左侧、`caption_btn_rect` 命中矩形包住圆点；渲染像素核对红/黄/绿圆点 `#FF5F57/#FEBC2E/#28C840`、顶行栏底色 `#1A1A1A`、tab 栏下方首行直接出现正文墨迹（>40 像素）。
- 更新 `window_caption_hover_and_close_min_max`（Terminal 三点新几何、style 1 居中 y）与 `terminal_active_tab_bottom_has_outward_flare_corners`（2 tab 间隙 2px、4 tab 宽阈值 112→106、末 tab 标题最右墨迹扫描保证 `'s'` 未被裁）。
- 负样本：顶空行断言 `area.y == strip.y + TERM_TAB_H` 对 `+6` 变异必然变红（本轮未实际跑变异，见边界）。

## 验证

- `cargo test -p aui-desktop`：**127 passed / 0 failed**（含 ADR-826 后并行会话新增用例；本轮 `+1` 新用例），仅存量警告（`aui-text` 4、`aui-calc` 1、`aui-desktop` tests 3 处并行会话遗留），本轮新增代码零警告。
- 栈帧（ELF 反汇编 `frame_one.py`）：`desktop_ui_loop` **27,000 B**、`Desktop::new` **31,448 B**，与 ADR-826 持平（未增大）。
- 内核构建：`--features live-iso,desktop-ui`，ELF 49,082,640 B sha256 `cbac0fc9b4ab02092cc751bfa1fc031ca70a96cb227883acd64a6ad695ec9507`；ISO `/root/Aurora-OS-beta-20261224-term-head.iso` 53,047,296 B sha256 `87328d99c460486db2b4f6cebca8e5b9f0cd9848c913a167210b24f57ef029f6`。
- QEMU/OVMF 1280×800 实拍 14 张 `term827-01-initial` … `term827-14-closed-tab`（`ready 3.80s`、`has_ready True`、`panic False`）：初始窗口无「终端 — aurora@os」标题行，红黄绿三点在活动 tab 左侧且与 tab 标题同高居中，tab 栏底紧贴首行 `Aurora OS 6.1.0-aurora (tty1)` 无空白带；悬停三点显示 `× / − / □` 7×7 符号；2/3/4 tab 标题完整、`+` 灰显；4 tab 切回 tab0/中间 tab 活动外突圆角仍在；正文拖选→右键菜单→复制→粘贴得到 `auror`，新坐标下菜单命中正常；悬停并点击 tab3 关闭按钮回到 3 tab。

## 边界

- Windows 按钮风格（style 1，右上三键）下终端 3/4 tab 时 `+`/tab 会与右侧三键重叠，默认 style 0 无此问题；未做进一步避让。
- 4 tab 时 tab 间隙压到 2px、图标距左缘 3px，标题仍完整但较 1/2 tab 紧凑；再窄的窗口或更大字号未验证。
- 窗口顶角圆角与 tab 栏填充的过渡按像素实拍核对，未做额外内凹裁切。
- 未实际运行变异证红；收尾时并行会话正在编辑 `window_button_style` / 编辑器标题栏，共享 `aui-desktop` 编译暂时失败，`tools/aurora.py check` 与基线快照本轮未能复跑（此前 127 passed 读数取自并行改动合入前的同一工作树）；未跑桌面档 ktests、全量判定表、Miri、fuzz；真机 M7 未验证；未新增 syscall / 堆 / unsafe / 浮点 / 锁；未提交（共享工作区并行会话改动交织）；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。