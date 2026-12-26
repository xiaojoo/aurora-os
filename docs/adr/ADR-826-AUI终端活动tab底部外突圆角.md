# ADR-826: AUI 终端活动 tab 底部外突圆角

状态：已采纳（2026-12-24，ADR-824 后同日继；用户圈出活动 tab 与正文交界左右两角，要求外突圆角，参考 Windows Terminal）

## 背景

ADR-823/824 交付的 AUI 终端里，活动 tab 是 `fill_round(r, 8, C_TERM_BG)` 再用矩形抹平底部圆角，底边与正文顶边是直角硬接、没有过渡。用户附两张截图：Aurora 活动 tab 底部左右两个角被红圈标出，Windows Terminal 的 PowerShell 活动 tab 同名两角是**向外鼓出的反向圆角（flare / inverted corner）**——深色 tab 底色在底角经圆弧向外扩到相邻区域、再落到正文顶边，和正文连成一片。

## 决策

### 1. 绘制原语：`fill_flare_corner`（`crates/aui-desktop/src/paint.rs`）

- 在 `rad×rad` 外接方块内铺「圆外」区域：左下角圆心取方块左上角 `(x_edge - rad, bottom - rad)`，右下角圆心取方块右上角 `(x_edge + rad, bottom - rad)`；圆弧从 tab 底边两端点 `(x_edge, bottom - rad)` 切向接到外沿 `(x_edge ± rad, bottom)`，与 top 圆角同半径 `rad = 8`。
- 覆盖率完全复用既有整数量具：每像素中心 1/8 像素固定点（`px8 = 8x+4, py8 = 8y+4`），`d2 = dx² + dy²` 经 `isqrt` 得 `d8`，圆内覆盖率 `cov8(d8 - r8)`，**外突区域覆盖率 = `255 - cov_in`**，再用 `paint_cov_px(t, x, y, cov, C_TERM_BG, false)` 抗锯齿写入——零浮点（满足 nofloat），边界像素与正文底色平滑过渡。
- 签名 `fill_flare_corner(t, x_edge, y_edge, rad, left, color)`：`left=true` 画左下角（方块在 `x_edge` 左侧、闭区间 `[x_edge-rad, x_edge)`），`false` 画右下角（`[x_edge, x_edge+rad)`）；`y_edge` 即 tab 底边/正文顶边。前后按目标尺寸夹取，`rad==0` 或空间不足直接返回。

### 2. 几何：tab 两侧内边距 4 → 8（`crates/aui-desktop/src/lib.rs`）

- 原因：`term_tab_rect(0).x` 距 `content_rect(Terminal).x` 原本只有 4px，8px 左外突会被内容区左缘裁掉一半、左右不对称。把 tab 栏左右内边距从 4px 提到 8px，给外突圆角留出完整 8px。
- `term_tab_slot_w`：`avail = s.w - (8 + 8 + TERM_TAB_PLUS_W + 4)`（原 `8 + 28 + 4`）；`term_tab_rect`：`x = s.x + 8 + i*slot`；`term_new_tab_rect`：`x = s.x + 8 + n*slot + 4`，右侧夹取改为 `s.w - (sz + 8)`。
- 代价核对：4 tab（窗口宽 520）时 `avail=470`、`slot=117`、tab 宽 113（原 119/115），标题可用宽 77px，QEMU 实拍确认四个 `aurora@os` 仍完整不裁；2/3 tab 槽宽 160/156 不变；`+` 按钮与关闭按钮相对位置不变。

### 3. 绘制顺序重排（`paint_term_tabs`）

1. 铺 `C_TERM_TABBAR` 整条；
2. **先**画栏底 1px 分隔线 `C_TERM_TAB_LINE`（原先在循环后画，会把外突圆角压在 `ly` 行的像素盖回分隔线色）；
3. 画非活动 tab 的悬停底 `fill_round(r, 8, C_TERM_TAB_HOVER)`；
4. 画活动 tab 本体：`fill_round(ar, 8, C_TERM_BG)` + **整宽**抹平底部圆角（`cut=min(h/2,10)`，x 从 `ar.x` 起宽 `ar.w`；原先 `x+1 / w-2` 漏掉两侧角列，会在外突圆角与 tab 底之间留 1px 竖缝）+ 底边两端各一枚 `fill_flare_corner(..., 8, ..., C_TERM_BG)`；
5. 再画所有 tab 的图标、标题、关闭按钮（含悬停 `×` 高亮）与右侧 `+` 按钮。

活动 tab 最后画底：外突圆角自然压过相邻非活动悬停底的下角；相邻 tab 之间 4px 间隙与分隔线在方块内被 `C_TERM_BG` 与圆弧 AA 覆盖，底边与正文无缝连成一块。

### 4. 测试与负样本（`crates/aui-desktop/src/tests.rs`）

- 新增 `terminal_active_tab_bottom_has_outward_flare_corners`：
  - 1 tab：`tab.x >= strip.x + 8`；底角外侧紧邻像素 `(r.x-1, bottom-1)` 与 `(r.x+r.w, bottom-1)` == `#0C0C0C`；外接方块外上角 `(r.x-7, bottom-8)` 与 `(r.x+r.w+6, bottom-8)` 保持栏底色 `#1A1A1A`（证明是圆弧不是整块方块）；`(r.x, bottom-1)` 与 `(r.x+r.w-1, bottom-1)` == `#0C0C0C`（无 1px 接缝）。
  - 2 tab：点 `+` 后活动 tab 左外突压进两 tab 间隙列 `r0.x+r0.w` == `#0C0C0C`；圆弧边界像素 `r0.x+r0.w-1` != 纯分隔线 `#2A2A2A`（证明抗锯齿过渡）。
  - 4 tab：`r.w >= 112` 且重新跑完整 `check` 像素断言。
- 变异证红：临时把左外突调用半径 `8 → 0`，该用例在「左下外突圆角应鼓出正文底色」处失败（`0xFF2A2A2A` vs `0xFF0C0C0C`）；还原并刷新文件时间戳后 126 passed 全绿。

## 验证

- `cargo test -p aui-desktop`：**126 passed / 0 failed**（ADR-824 收尾 124 + 并行会话 +1 + 本轮 +1）；仅存量警告（`aui-text` 4、`aui-calc` 1、`aui-desktop` tests 3 处并行会话遗留），本轮新增代码零警告。
- 栈帧（ELF 反汇编 `frame_one.py`）：`desktop_ui_loop` 26,984→**27,000 B**（+16）、`Desktop::new` 31,432→**31,448 B**（+16）；启动路径合计 232+104+27,000+31,448+4,856 = **63,640 B / 65,288 B**，余约 **1.6 KiB**。
- 内核构建：`--features live-iso,desktop-ui`，ELF 49,088,344 B sha256 `2e288b6914692ea2f111ccc2c77064a44f09a2050af28a4a4108891205854299`；ISO `/root/Aurora-OS-beta-20261224-term-flare.iso` 53,051,392 B sha256 `22addf571e291950cdea35f2742f830259875a65fcb5ad1adf31afff5f316994`。
- QEMU/OVMF 1280×800 实拍 9 张 `term825-01-one-tab` … `term825-09-hover-close`（`ready 3.80s`、`has_ready True`、`panic False`）：单 tab 底角左右外突圆弧经 5× 放大核对与正文同色相连；2/3/4 tab 逐级新建，4 tab 四个 `aurora@os ×` 标题完整、`+` 灰显，活动 tab（末个/切回 tab0/切到中间 tab2）底角外突正常；悬停邻 tab 时悬停底右下角被活动 tab 外突圆弧自然切出。
- `python tools/aurora.py check` 与基线快照随后复跑（见 BACKLOG 实测行）。

## 边界

- 外突半径固定 8px，与 top 圆角一致，不随窗口缩放变化；不绘制正文顶边的内凹圆角（正文本身仍是直角矩形铺 `C_TERM_BG`，靠同色相连）。
- 相邻非活动 tab 的悬停底仍是全高 29px 圆角胶囊（未像 Windows Terminal 那样做「非活动 tab 更矮」的底部留白）；外突弧只切掉其下角至多 4px。
- 未跑桌面档 ktests、全量判定表、Miri、fuzz；真机 M7 未验证；未新增 syscall / 堆 / unsafe / 浮点 / 锁；未提交（共享工作区并行会话改动交织）；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。