# ADR-823: AUI 终端多标签与输入行跟随内容

状态：已采纳（2026-12-24，ADR-820 同日后继；编号顺延避开并行会话已占的 821/822）

## 背景

ADR-820 交付的 AUI 终端存在两点用户反馈：① `paint_terminal` 把输入行固定在内容区最后一行（`area.y + (rows-1)*16`），输出少时提示符与上方内容之间出现大片空白，底部输入与上面内容脱开（用户截图红框）；② 只支持单会话，缺少 Windows Terminal 那样的多 Tab 栏。用户要求把输入行紧贴最后一行输出（参考无 UI CLI / PowerShell 的连续滚动排版），并支持多 Tab（每 tab 独立会话、图标+`aurora@os` 标题+关闭 `×`、活动 tab 用正文底色、右侧 `+` 新建，最多 4 个）。

约束：`desktop-ui` 档与 `run_ktests_and_finish` 共用 64 KiB 启动栈，ADR-820 时 `Desktop` 已 25,880 B、入口差 65,288 B 余量仅约 2.7 KB；直接 `[TermState; 4]`（旧 `TermState` = 3,232 B → 12.9 KB）必然 `#DF`。因此先做**紧凑重设计**再上多 tab。

## 决策

1. **`TermState` 紧凑重设计**（`crates/aui-desktop/src/apps.rs`）：
   - 常量 `TERM_TABS=4`、`TERM_BUF=640`、`TERM_LINE_BYTES=160`、`TERM_INPUT_MAX=96`、`TERM_HISTORY=3`、`TERM_HIST_BYTES=96`、`TERM_CWD_MAX=44`、`TERM_PROMPT_MAX=64`；删除 `TERM_LINES=64` 以及 `pend/offs/lens/count` 元数据、每 tab 的 `prompt` 缓冲与 `req` 字段。
   - 回滚区 = 平铺紧凑字节缓冲 `buf:[u8;TERM_BUF]` + `buf_len` + 未换行残行 `cur_line/cur_line_len`（残行直接写在 `buf_len` 之后，不提交）；`\n` 或 `finish_output()` 才提交为逻辑行；超 `TERM_BUF` 时**按整行前缀丢弃**（不撕行）；`line(i) -> &str` 接口不变，`visual_rows/max_scroll/scroll_by` 语义不变。
   - 提示符改为按需现算 `prompt(&mut [u8; TERM_PROMPT_MAX])`（根 `aurora@os:~$ `，非根 `aurora@os:<abs>$ `），不再占每 tab 常驻内存。
   - 实测 `size_of::<TermState>() = 796 B`（旧 3,232 B），`size_of::<TermTabs>() = 3,628 B`，`size_of::<Desktop>() = 26,296 B`（旧 25,896 B，仅 +400 B）。
2. **共享命令历史与多 tab 容器**（`apps.rs`）：
   - `TermHistory { entries:[[u8;TERM_HIST_BYTES];TERM_HISTORY], lens, total, pos }`，`push`（去重、满则丢最旧）/`up`/`down`/`current`/`reset_pos`；历史从单 tab 提到 `TermTabs` 全 tab 共享。
   - `TermTabs { tabs:[TermState; TERM_TABS], active:u8, count:u8, hist:TermHistory, req:Option<TermRequest> }`，`const fn empty()` 用 `ROOT_TAB` 模板避免调试构建在栈上造大临时；接口 `tab_count/active_tab/new_tab/switch_tab/close_tab` 与对活动 tab 的转发 `count/line/visual_rows/max_scroll/scroll/reset_scroll/scroll_by/feed/finish_output/clear/set_cwd/cwd/input_text/prompt/key/take_request/history_up/history_down`。
   - `close_tab(i)` 从 `i` 向 `count-1` 依次 `tabs.swap` 冒泡并重置末槽、活动索引夹在有效范围；`new_tab/switch_tab/close_tab` 均 `hist.reset_pos()`。
   - 可打印字符/退格在 `scroll>0` 时复位 `scroll=0`（历史上下翻同样复位），保证输入时立即回到跟进尾部。
3. **几何与命中**（`crates/aui-desktop/src/lib.rs`）：
   - 常量 `TERM_TAB_H=34`、`TERM_TAB_MAX_SLOT=160`、`TERM_TAB_PLUS_W=28`；`Desktop.term: TermTabs = TermTabs::empty()`。
   - `term_tab_strip_rect()` = content_rect 顶部 34px；`term_tab_slot_w()` = `(avail / n).clamp(36, 160)`（`avail = strip.w - 8 - 28 - 4`）；`term_tab_rect(i) = (strip.x+4+i*slot, strip.y+5, slot-4, 29)`；`term_tab_close_rect(i)` = tab 右端 2px 边距内的 14×14；`term_new_tab_rect()` = `strip.x+4+n*slot+4` 处 26×26 且限 strip 右缘内；`term_lines_area()` = `content.y+TERM_TAB_H+6` 起、宽减 24、高减 `TERM_TAB_H+16`；`term_visible()` 改 `rows-1`（不再限制在 `TERM_LINES`）；`term_cols()=(w/8).max(8)` 不变。
   - `hover_rect_at` 增 `App::Terminal` 分支（close rect → tab rect → `+`，`count==TERM_TABS` 时 `+` 不返回）；`app_click` 增 `App::Terminal => term_app_click(x,y)`：先逐个 tab 的 `×`（`count==1` 时 `close_app`，否则 `close_tab`），再 tab 切换，最后 `+` 新建；命中返回 `content_rect` 脏矩形。
   - `term_finish` 改 `self.term.reset_scroll()`；`term_close_window`（`exit` 命令）多 tab 时只 `close_tab(active)` 返回内容区脏矩形，单 tab 时才 `close_app`。
4. **绘制**（`crates/aui-desktop/src/paint.rs`）：
   - 新增颜色 `C_TERM_TABBAR=#1A1A1A`、`C_TERM_TAB_HOVER=#2C2C2C`、`C_TERM_TAB_LINE=#2A2A2A`、`C_TERM_TAB_TX=#F2F2F2`、`C_TERM_TAB_TX2=#999999`。
   - 新增 `paint_term_tabs`：先铺条色；每 tab 活动→`C_TERM_BG` + `fill_round` 抹平底部圆角、非活动 hover→`#2C2C2C`；`Icon::Terminal` 12px 在 `x+4`；标题 `"aurora@os"` 用 `draw_text_clipped`（`tx=icon.x+12+3`，`max_x=cr.x-1`，16px 居中）；close rect hover 底色 `#3A3A3A` + `Icon::CloseGlyph` 9px；栏底 34-1 处分隔线、活动 tab 段盖回 `C_TERM_BG`；`+` 按钮 26×26（hover 圆角底，11×1+1×11 十字，满 `TERM_TABS` 时变 `#555555` 灰显）。
   - 重写 `paint_terminal`：`scroll==0` 时若 `total+1 <= rows` 则 `start=0, end=total, prompt_row=total`（提示符紧跟最后一行内容，下方留空）；否则 `start=total+1-rows, prompt_row=rows-1`（满屏后提示符贴底并随滚动上推）；`scroll>0` 时 `start=total-vis-scroll, end=start+vis, prompt_row=MAX`（回看时不画提示符）；提示符用局部 `[0u8; TERM_PROMPT_MAX]` 现算；光标 8×2 下划线仍仅 `focus && scroll==0`。
5. **测试**（`crates/aui-desktop/src/tests.rs`）：
   - 重写 `terminal_focus_typing_scroll_and_clear`（`term.scroll()` 方法、`TERM_INPUT_MAX+12` 次键入触发溢出文案、`prompt(&mut pb)`、键入复位 scroll 断言）与 `term_state_stream_wrap_history_and_ctrl_keys`（`TermState`+`TermTabs`，用 `TERM_BUF` 字节上限断言取代 `TERM_LINES` 行数上限）。
   - 新增 `terminal_tabs_input_follows_content_and_multi_tab`：像素锚点验证初始横幅在第 1 行、提示符紧随其后（第 2 行与底行空）；`help` 满屏后顶行有字且提示符贴底；滚轮上翻后底行空、倒数第 2 行有字；点 `+` 新建/切 tab 各自独立 cwd 与输出；满 4 tab 后 `+` 无效；tab 栏像素色 `#1A1A1A`、活动 tab 顶中心 `#0C0C0C`；`term_close_window` 多 tab 只关当前 tab；点非活动 tab 的 `×`、循环点活动 `×`、最后一个 tab 关闭窗口。
   - 收尾时给 `TermTabs` 11 个转发方法补 `///` 文档注释，`aui-desktop` 本轮新增 warning 为 0（存量 5 条 lib、3 条 lib test 来自并行会话）。

## 验证

- 宿主：`cargo test -p aui-desktop` → **123 passed / 0 failed**（本轮落地时 120，收尾时并行会话又增 3 条）；本轮新增/改写的 3 条终端用例单跑通过。
- 静态门禁：`PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python tools/aurora.py check` → exit=0，**56 道门禁全 ok**（含 `check-kernel-build`、`check-doc-numbers`、`check-ktest-frame-baseline`）；`gen_baseline_snapshot.py --check` → `baseline ok: tests=1448 fuzz=6 checks=56`。
- 栈帧（WSL `objdump` 实测，`/root/term817-target/.../aurora-kernel`）：`desktop_ui_loop` 26,632 → **26,936 B**、`Desktop::new` 30,696 → **31,352 B**；启动路径（232 + 104 + 26,936 + 31,352 + `reset_defaults` 4,856 = 63,480 B）对入口可用 65,288 B 仍余约 1.8 KB，与 QEMU 实测无 `#DF` 一致（该帧数随共享工作区并行会话改动会漂）。
- 内核与镜像（`.scratch/build_iso821.sh`，`--features live-iso,desktop-ui`，`CARGO_TARGET_DIR=/root/term817-target`）：ELF 48,979,912 B sha256 `57f3c98f486b29934a70dd6a88d0d722262fa174164fc953d3065d2e82f80d63`；ISO `/root/Aurora-OS-beta-20261224-term-tabs.iso` 52,942,848 B sha256 `5ef049c4fd8c87d860f1911604c18551c64cf1bc77c1fe26faf515453e8163f6`（构建时树中含并行会话改动）。
- QEMU/OVMF/KVM 实拍（`.scratch/qmp821_tabs.py`，1280×800，`ready 4.20s`、`has_ready True panic False`）：15 张 `term821-01-initial` … `term821-15-exit-last-tab`。核对通过：初始提示符紧跟横幅、下方留空；`help` 满屏提示符贴底；`clear` + `pwd` 后内容少时提示符跟随内容；`cd /DOCS` 后提示符变 `aurora@os:/DOCS$`；点 `+` 后第 2 tab 活动且空白；tab2 跑 `whoami`/`ls /`、tab3 跑 `pwd`；切回 tab1 旧输出保留；悬停 `×` 出现圆角高亮底；点 `×` 关闭 tab2；3 tab 槽宽自适应、标题完整；4 tab 收紧内边距后标题完整 `aurora@os`、`+` 灰显且点击无效；关闭 tab0 后剩 3 tab 槽宽变宽；`exit` 先只关当前 tab，最后一个 tab 再 `exit` 关窗。

## 未做与边界

- 回滚容量取舍：`TERM_BUF=640`，61 列宽时约 10 行（旧 `TERM_LINES=64` / `TERM_BUF=2048`）；`TERM_INPUT_MAX` 128→96、`TERM_CWD_MAX` 64→44、`TERM_HISTORY` 4→3，历史为全 tab 共享而非每 tab 独立。
- 未做 Ctrl+T/Ctrl+W 快捷键、tab 重命名/拖拽排序、关闭按钮下拉菜单；`+` 只有新建、无下拉预设；非活动 tab 悬停关闭按钮时不同时高亮 tab 底。
- 未跑桌面档 ktests、全量判定表、Miri、fuzz；真机 M7 未验证。
- 未提交：共享工作区 `aui-desktop`、`kernel/src/main.rs`、`docs/adr/INDEX.md`、`BACKLOG.md` 有并行会话（ADR-810..822）大量未提交改动并与本轮交织，本轮未 stage 任何文件。
- AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。