# ADR-824: AUI 终端文本选区与右键菜单

状态：已采纳（2026-12-24，ADR-823 后同日继；用户要求终端「加上右键功能，也要可以选中」）

## 背景

ADR-820/823 交付的 AUI 终端只有键盘输入与滚轮回看，不能选中输出文本，也没有右键菜单（标题栏右键仍是通用的最小化/最大化/关闭窗口菜单）。用户要求终端补齐 Windows Terminal 风格的文本选中与右键操作菜单：左键拖选、全选、复制/粘贴、清屏、新建/关闭标签页，且尽量不增加启动栈占用（ADR-823 后 64 KiB 启动栈余量约 1.8 KB）。

## 决策

### 1. 选区模型（`crates/aui-desktop/src/apps.rs`）

- `TermState` 新增 5 个字段：`sel_on: bool`、`sel_a_line/sel_a_off: u16`（锚点）、`sel_f_line/sel_f_off: u16`（焦点）。坐标是**逻辑坐标**（已提交逻辑行下标 + 行内字节偏移），不是视觉行列——窗口缩放改列宽折行后选区仍然正确，回看滚动也不影响；每 tab 各自保存自己的选区。
- `view_layout(cols, rows) -> (start_v, end_v, prompt_row)`：把 ADR-823 `paint_terminal` 里的视口排版公式（贴底内容少→提示符紧跟内容；满屏→`start=total+1-rows, prompt_row=rows-1`；回看→`prompt_row=MAX`）提到 `TermState`，绘制与鼠标命中共用同一份，避免两处漂移。
- `locate_cell(v, col, cols) -> (line, off)`：视觉行下标（跨逻辑行的全局折行序）+ 视觉列 → 逻辑坐标；宽度按 ASCII=1 格、非 ASCII=2 格与绘制一致；超出已提交行时夹到最后一行行尾。
- `sel_range()`：锚点/焦点按 `(行, 偏移)` 排序并夹取现有行长度；未拖动（锚点==焦点）或没有可选中内容时为 `None`（即 `has_selection()==false`）。
- `byte_selected(line, start, end)`：逻辑行上字节区间是否被覆盖，用于逐字符铺选区底；`selected_text(out)`：按逻辑行抄出选区，中间行之间补 `\n`（逻辑换行，不按视觉折行拆行），按 UTF-8 字符边界截断到调用方缓冲容量，返回写入字节数。
- `select_start(p)` / `select_to(p)` / `select_all()` / `clear_selection()` / `selection_contains(p)`（左闭右开 `[起点, 终点)`：点在选区末尾之后的外侧不算命中原选区，右键时据此决定保留还是取消）。
- 选区生命周期：`feed`（非空输出，可能挤掉最旧行导致行下标前移）、`push_line`、`clear`、`set_input`（历史上下翻）都会清选区；`TermTabs::key` 在派发任何按键前清选区（打字即取消选中，与 Windows Terminal 一致）。
- `TermTabs::paste(text) -> bool`：把剪贴板文本贴进活动 tab 的输入行——只收可打印 ASCII（`\t`→空格、`\r`/`\n` 与非 ASCII 丢弃，不执行粘贴内容），受 `TERM_INPUT_MAX=96` 与 `overflow` 约束，清选区并把 `scroll` 复位贴底；全部方法都有 `///` 文档注释（无 missing-documentation 警告）。

### 2. 命中与鼠标/键盘交互（`crates/aui-desktop/src/lib.rs`）

- `Desktop` 新增 `term_drag: bool`：`on_click` 开头与 `on_pointer_move(!left_down)` 复位（与 `editor_drag` 同位）；右键菜单打开时也复位。
- `term_pos_at(x, y) -> Option<(u16, u16)>`：像素 → 逻辑坐标。用 `view_layout` 求当前可见的内容行数（贴底短内容时只有 `total` 行，满屏时 `rows-1` 行，回看时 `vis` 行）；`row >= content_rows`（点在正文下方空行/输入行）或 `col > cols` 时夹到最后一行行尾，拖动越出正文区上下也能拉到首/末行。仅当 `term_lines_area` 非空时工作。
- `term_app_click` 末尾：命中 `term_lines_area` 时 `select_start(term_pos_at)` 并置 `term_drag=true`（返回正文脏矩形）；点 tab 栏空白等其他位置时清选区。
- `on_pointer_move` 新增终端拖动分支（排在 `editor_drag` 之后）：`left_down && term_drag && focused==Terminal` 时 `select_to(term_pos_at(x, y))`，变化则标脏正文区。
- `on_key` 的 `App::Terminal` 分支在转发 `term.key(key)` 之前拦截三个控制码：
  - `0x03`（Ctrl+C）：**有选区**时调 `term_copy()`（复制、保留选区、不发 `^C`）；**无选区**时仍透传给终端回显 `^C`（保留 ADR-820 行为）。
  - `0x16`（Ctrl+V）：`term_paste()` 贴剪贴板文本进输入行（原实现忽略该字节）。
  - `0x01`（Ctrl+A）：`term_select_all()` 全选滚动区（原实现忽略该字节）。
- `term_copy()`：用局部 `[0u8; TERM_BUF]`（640 B）接 `selected_text`，写入**与编辑器共用的桌面剪贴板** `self.editor.clip`（`aui_editor::Clip`，容量 512 B，超出按字符边界截断）——终端里复制的文本可直接粘贴到编辑器，反之亦然。`term_paste()` 读 `editor.clip.text()` 交给 `term.paste`（不相交字段借用，无临时缓冲）。

### 3. 终端右键菜单（`lib.rs` + `paint.rs`）

- 新常量：`CTX_TARGET_TERMINAL = -4`；`TERM_CTX_W = 236`、`TERM_CTX_H = 198`（6 项×28 + 2 分隔×9 + 上下 6+6）；`TERM_CTX_LABELS = ["复制","粘贴","全选","清屏","新建标签页","关闭标签页"]`；`TERM_CTX_SHORTCUTS = ["Ctrl+C","Ctrl+V","Ctrl+A","Ctrl+L","",""]`；`TERM_CTX_SEPS = [2, 3]`（全选后、清屏后画分隔线）。
- `ctx_menu_size` / `ctx_items` / `ctx_item_offset` 增加终端分支（`item_offset = 6 + i*28 + 分隔数*9`）。
- `term_ctx_item_enabled(i)`：0 复制=`has_selection()`；1 粘贴=`!editor.clip.is_empty()`；2 全选=`count()>0`；3 清屏=true；4 新建标签页=`tab_count()<TERM_TABS`；5 关闭标签页=true。
- `on_right_click_inner` 新增终端分支（要求 `app==Terminal` 且点落在标题栏之下的 `content_rect` 内；标题栏右键仍是窗口菜单）：先 `term_pos_at` + `selection_contains` 决定是否保留选区（选区内保留、选区外清掉并标脏正文），再把菜单夹回终端正文内（右/下放不下时向左/上翻转，与编辑器同一算法），写 `CtxMenu{target: CTX_TARGET_TERMINAL}` 并启动弹出动画。
- `run_ctx_action` 增加终端目标分支 → `run_term_ctx_action(idx)`：复制→`term_copy()`（保留选区）；粘贴→`term_paste()`；全选→`term_select_all()`；清屏→`term.clear()`（选区一并清掉，输入行保留）；新建标签页→`term.new_tab()`；关闭标签页→`term_close_window()`（多 tab 只关当前 tab，最后一个 tab 才关窗——与 `exit` 命令一致）。禁用项点击直接 `Update::none()`。
- 绘制：`C_TERM_SEL_BG = #264F78`、`C_TERM_SEL_TX = #FFFFFF`；`paint_terminal` 改用 `d.term.view_layout`，逐字符查 `byte_selected(line, off, off+len)` 命中时先 `fill_rect` 铺选区底（宽字 16px、夹到 `max_x`）再以 `C_TERM_SEL_TX` 画字；光标条件由 `scroll==0` 改为 `prompt_row != usize::MAX`（等价，因为 `view_layout` 已吸收夹取后的 scroll）。
- `paint_context_menu` 终端项沿用非编辑器的深色磨砂底与悬浮底：启用文字 `C_GLASS_INK`、禁用 `argb(0x66, T_GLASS_INK)`；快捷键提示右对齐（启用 `argb(0x99, …)`、禁用 `argb(0x55, …)`）；分隔线位置按 `is_term` 用 `[6+3*28, 6+4*28+9]`。

### 4. 测试（`crates/aui-desktop/src/tests.rs`）

- 新增 `terminal_selection_drag_copy_paste_and_context_menu`（9 段）：
  1. 左键按下未拖动 `has_selection()==false`；拖到第 0 行第 5 列选中 `hello`，像素锚点选中格 `#264F78`、未选中格 `#0C0C0C`；
  2. 跨行拖到第 1 行第 7 列得 `hello world\nsecond `；再拖出正文区下方夹到内容末尾得整两行；
  3. 选区内右键打开 `CTX_TARGET_TERMINAL` 菜单（6 项、236×198），保留选区，复制亮/粘贴灰，渲染不 panic 且盖住正文底色；点复制写入 `editor.clip` 并保留选区；
  4. 选区外右键清选区且复制禁用；点全选得两行全文；
  5. 选区内右键点粘贴：文本进输入行且换行被丢（`hello worldsecond line`），选区清空；
  6. 键盘 Ctrl+A 全选、有选区 Ctrl+C 复制且不新增 `^C` 行、无选区 Ctrl+C 回显 `^C` 清输入、Ctrl+V 贴入 `ls /`；
  7. 右键点清屏：`count()==0`、选区清掉、输入行 `ls /` 保留；
  8. 右键新建标签页→2 tab；再右键关闭标签页→回 1 tab 且窗口仍开；
  9. 正文右下角右键时菜单夹回 `content_rect` 内；Esc 关闭菜单。

## 验证

- 宿主：`cargo test -p aui-desktop` → **124 passed / 0 failed**（含新用例；本轮落盘时 122→123，收尾时并行会话又加 1 条至 124）；终端 4 条用例单跑全绿；本轮新增编译警告为 0（存量 `aui-text` 4、`aui-calc` 1、`aui-desktop` lib test 3 均为并行会话遗留）。
- 静态门禁：`PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python tools/aurora.py check` → exit=0，**56/56 门禁全 ok**；因新增 1 条宿主测试，`check-doc-numbers` 要求 `docs/BASELINE.md` 的 `host_tests` 1447→1448，已用 `python tools/gen_baseline_snapshot.py --write` 重生 `docs/baseline-snapshot.json` 与 `docs/BASELINE.md`；复跑时并行会话又新增 1 条测试使实际为 1449，快照已按 1449 再次重生，最终 `check` 56/56 全绿。
- 栈帧（WSL `objdump`，`/root/term817-target/.../aurora-kernel`，`.scratch/frame_one.py`）：`desktop_ui_loop` 26,936 → **26,984 B**（+48，`term_drag` + `TermTabs` 内 4 份选区字段）；`Desktop::new` 31,352 → **31,432 B**（+80）；启动路径（232+104+26,984+31,432+`reset_defaults` 4,856 = 63,608 B）对入口可用 65,288 B 仍余约 1.68 KB，QEMU 实测无 `#DF`（帧数随共享工作区并行会话改动会漂）。
- 内核与镜像（`.scratch/build_iso824.sh`，`--features live-iso,desktop-ui`，`CARGO_TARGET_DIR=/root/term817-target`）：ELF 49,050,776 B sha256 `b89ca131e5708130c5d0d0e43185fa2f826d36493941a2027d673716ba356982`；ISO `/root/Aurora-OS-beta-20261224-term-sel.iso` 53,014,528 B sha256 `0dfe57930232eace10b2e27fbd5f355416e97c2f4e6c3d7db1789c3613736320`（构建时树中含并行会话改动）。
- QEMU/OVMF/KVM 实拍（`.scratch/qmp824_sel.py`，1280×800，`ready 3.40s`、`has_ready True panic False`）：14 张 `term824-01-initial` … `term824-14-closed-tab`。核对通过：拖选两行出现选区蓝底（放大图 `term824-04-zoom.png` 见 `clear: done` 整行 + 下一行首字母 `a` 高亮）；选区内右键弹出深色磨砂菜单（复制亮/粘贴灰/全选/清屏/新建标签页/关闭标签页，分隔线两处）；点复制后保留选区；再右键点粘贴输入行变 `aurora@os:~$ clear: donea_`（换行被丢）；点终端外取消选区后右键复制/全选变灰、粘贴亮；点全选三行全蓝；右键清屏后正文清空（复制/全选/清屏后的菜单项灰显，粘贴仍亮，输入行保留）；右键新建标签页→ `aurora@os` 第二个 tab 活动且空白；右键关闭标签页→回到原 tab 且原输入行仍在、窗口保持打开。

## 未做与边界

- 选区只覆盖已提交的滚动区逻辑行：提示符与输入行本身不可选中（「全选」也只选滚动区）；复制文本按逻辑行以 `\n` 连接，不按视觉折行断行。
- 未做双击选词/三击选行、拖到正文上下边缘时自动滚屏、选区跟随滚轮自动滚动、选区拖拽复制（DnD）。
- 粘贴只收可打印 ASCII 且不附加回车（不会执行粘贴的文本）；剪贴板沿用编辑器 `Clip` 的 512 B 上限，超过 512 B 的选区复制会被按字符边界截断。
- 没有新增键盘快捷键给「新建/关闭标签页」（菜单里对应两行无快捷键提示）；也未把终端按钮接入 ADR-822 的「手形指针」登记（tab 栏命中保持原有箭头）。
- 未跑桌面档 ktests、全量判定表、Miri、fuzz；真机 M7 未验证。
- 未提交：共享工作区 `crates/aui-desktop/src/{apps,lib,paint,tests}.rs`、`docs/BASELINE.md`、`docs/baseline-snapshot.json`、`docs/adr/INDEX.md`、`BACKLOG.md` 有并行会话（ADR-810..823）改动交织，本轮未 stage 任何文件；AOCI 索引未更新（本会话 AOCI MCP 工具不可用）。