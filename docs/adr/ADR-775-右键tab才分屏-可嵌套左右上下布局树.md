# ADR-775：右键选中 tab 才分屏——可嵌套左右/上下分屏树与默认单窗

状态：已采纳（2026-12-21；WSL `framebuffer` 182/182、`framebuffer,ps2-mouse` 184/184、`check` 57/57、QEMU/QMP 与 VMware 内启动目视实测；全量矩阵、Miri/CI 未验证）
日期：2026-12-21
关联：ADR-770（平铺分屏几何）、ADR-771（分屏窗格自带 tab 栏）、ADR-772（贴顶 tab 栏）、ADR-773（每窗格 +/∨）、ADR-774（菜单纵向锚定）

## 1. 背景

ADR-770–774 的分屏是**自动扁平平铺**：`LiveTerm::tiled_rects` 只要非浮窗、`Chrome::Normal` 且打开的会话数 `>= 2` 就调用 `fbcon::tile_rects`，开机默认 2 个会话自动左右分屏；`∨` 菜单里的“分屏: 左右/上下”（动作 `0x10`）只全局翻转 `tile_stack`，同一层只能有一种方向。鼠标驱动只把左键（bit0）按下沿排队，右键（bit1）被丢弃。

用户要求：

- 默认**不分屏**（单窗全局标签条 + 活动会话正文）；
- 在某个 tab 上**鼠标右键**才弹出分屏菜单，只对右键选中的那个 tab 执行**左右分屏 / 上下分屏 / 取消分屏**；
- 允许**左右与上下同时存在**（VS Code 编辑器组式嵌套），取消后合并回单窗。

## 2. 决策

1. **右键单独排队**（`kernel/src/input/mouse.rs`）：ISR 解码更新 `BTNS` 后检测 bit1 的按下沿（`btns & 0x02 != 0 && prev & 0x02 == 0`），记录坐标并置 `RCLICK_PENDING`；新增 `inject_right_click(x,y)`、`has_right_click()`、`take_right_click() -> Option<(i32,i32)>`。左键 `CLICK_*`/`take_click()` 路径不变，两队列互不消费。
2. **可嵌套布局树**（`kernel/src/display/fbcon.rs`）：固定容量 `LayoutTree`（`MAX_PANES = SESSIONS = 4`，`MAX_LAYOUT_NODES = 2*MAX_PANES-1`），结点 `LayoutNode { leaf, axis, a, b }`，`SplitAxis::{LeftRight, TopBottom}`。`split_leaf(pane, new_pane, axis)` 只把指定叶子替换为 `Split(axis, pane, new_pane)`，其余子树原样保留；`remove_pane(pane)` 删除叶子并由兄弟子树折叠补位；`layout_rects(cols, rows)` 递归平分（左右宽 `(w+1)/2` + 余数，上下高 `(h+1)/2` + 余数），任一叶宽 `< 8` 格或高 `< PANE_TAB_ROWS+1` 时整体返回全 `None`。旧 `tile_rects`/`tile_at` 等扁平 API 保留，仅供既有 ktest 与历史路径。
3. **默认单窗**（`kernel/src/main.rs`）：`LiveTerm` 删除 `tile_stack`，新增 `split_on=false`、`split_tree=LayoutTree::empty()`、`panes: [PaneState; SESSIONS]`、`focus_pane`、`pending_split` 与右键菜单状态（`ctx_open/ctx_tab/ctx_ax/ctx_ay/ctx_hover`）。`tiled_rects` 只在 `split_on && !float && Chrome::Normal && split_tree.leaf_count() >= 2` 时返回布局；默认直接 `None` 走原全局标签条 + 单正文，不再因为打开两个会话自动平铺。`sync_panes` 随 `sync_sessions` 每拍对齐：剔除关闭会话、空窗格折叠、维持聚焦窗格/活动会话自洽，并在新建 shell 到来时完成待定分屏。
4. **每窗格多 tab**：`PaneState { tabs: u8, active: u8 }` 以会话槽位掩码记录该窗格标签条；`pane_strip_geom(r, n_tabs)` 给等宽 tab（最大 `PANE_TAB_CELLS*CELL_W=104 px`）并在其后留 64 px 控件区（4px 间隙 + 28px `+` + 32px 间隔 + 28px `∨`），`pane_tab_hit(r,n,x,y) -> Option<(usize, close)>`、`pane_ctrl_hit(r,n,x,y) -> Option<u8>`（0=`+`，1=`∨`）；`Term::paint_pane_bar`/`paint_pane_tab_item`/`paint_pane_ctrl_geom` 按窗格绘制，`tiled_frame` 对每个叶窗格绘制自己的 tab 栏并重画其活动会话正文，聚焦窗格记录光标与 `tile_vp`。
5. **tab 右键菜单**：`ctx_menu_rect(cols, fh_px, ax_px, ay_px, n_rows)` 以 `(ax/8, ay+2)` 为锚，右侧/底部越界夹回屏内；`ctx_menu_hit` 与绘制同源。行 0“左右分屏 Split Right”、行 1“上下分屏 Split Down”、行 2“取消分屏 合并”；`can_split_tab` 按容量与几何置灰。右键只命中 tab（`tab_under`），否则忽略；菜单打开时左键点行执行、点外面关闭并吞掉该击，悬停只局部重画菜单行。`split_tab(slot, axis)`：未分屏时先懒初始化 `split_on=true`、`panes[0].tabs=open_bits`，若该窗格有 `>=2` 个 tab 则只把右键选中的会话移到新窗格（源窗格保留其余 tab 并重选 active）；若只有 1 个 tab 且仍有空会话格（`open_n < session_limit()`）则 `request_spawn()` 并记 `pending_split=(pane, axis)`，待新 shell 起来后在右/下成新窗格；容量满时菜单项置灰并写日志。`cancel_split()` 清回 `split_on=false` 合并为单窗全局标签条。
6. **旧路径接线**：`hit_test`/`tiled_hit`/`tiled_ctrl_at`/`pane_ctrl_left`/`tile_tab_close` 在分屏产品路径不再使用；分屏下 `∨` 菜单（会话列表/新建 shell/设置）由 `pane_click` 打开并锚到该窗格标签栏顶部（`menu_anchor_y = rects[p].y * CELL_H`）；`repaint` 整帧重画后叠加右键菜单，`sig` 末位不再含已删的 `tile_stack`；`sync_panes`/`split_hash` 把窗格分配、焦点与树结点混入 `tile_hash`。

## 3. 判据与负样本

- `kernel/src/ktests/display/mod.rs::t_tile_geom` 扩展（`framebuffer` 档；右键队列子项仅在 `ps2-mouse` 档编译）：
  - 嵌套树：`one_pane(0).split_leaf(0,1,LeftRight).split_leaf(1,2,TopBottom)` → 三叶矩形左全高 80×42、右上/右下各 80×21（`嵌套`）；
  - 再切右下叶 `split_leaf(2,3,LeftRight)` → 其余三叶矩形不动，右下分为 40+40 两叶（`只切选中`）；
  - `remove_pane(1)` → 右侧上下子树折叠为全高单叶（`折叠`）；缩到 15 列时整体回退全 `None`（`嵌套退化`）；
  - 多 tab 窗格：`pane_strip_geom(rr,2)` 得 tab 宽 104、`+` 在 `x0+212`、`∨` 在 `x0+244`；`pane_tab_hit` 命中 tab0/tab1 与关闭区；`pane_ctrl_hit` 命中 `+`/`∨`（`多tab条/多tab命中/多tab控件`）；
  - 右键菜单：`ctx_menu_rect(160,800,50,19,3)==(6,21,3)`，行命中 41/73/105 为 `Some(0/1/2)`，界外 `None`；底部越界 `ctx_menu_rect(160,800,1200,790,3)==(129,696,3)`（`右键菜单`）；
  - 右键队列：`inject_click(11,22)+inject_right_click(33,44)` 后两 `has_*` 为真，取右键不消费左键，取走即清（`右键队列`）。
- 变异证红（均在 WSL 实跑后还原）：
  - `split_rec` 忽略 `axis` 恒为 `LeftRight` → `build/run-226.log`：`嵌套=false 只切选中=false ⇒ false`，`ktests: total=182 passed=181 failed=1`，`判定=FAIL qemu_rc=35`；
  - `ctx_menu_rect` 纵向偏移 `+2` 改 `+42` → `build/run-227.log`：`右键菜单=false ⇒ false`，`passed=181 failed=1`，`FAIL`；
  - `take_right_click` 的 `swap(false)` 改 `load`（取走不清待处理位）→ `build/run-230.log`（`framebuffer,ps2-mouse`）：`右键队列=false ⇒ false`，`total=184 passed=183 failed=1`，`FAIL`；
  - 还原后正向：`build/run-231.log`（`framebuffer`）`ktests: total=182 passed=182 failed=0`，`PASS qemu_rc=33`；`build/run-232.log`（`framebuffer,ps2-mouse`）`ktests: total=184 passed=184 failed=0`，`PASS qemu_rc=33`；两档构建均 0 warning。

## 4. 验证

- WSL `CARGO_INCREMENTAL=0 python3 tools/aurora.py build --features live-iso`：0 warning，内核 34,823,016 字节，sha256 `232bc8c56af4ca4055d2ca2fcef15996396daf0d151576f5686213a4f408ef29`。
- WSL `check`：**57/57 ok**（`/tmp/check-775.log`）；`module-interfaces.toml` 补登记新公开项，AUI 文档更新为 `fbcon.rs` **4 180 行 / 90 个 `pub fn`**。
- 最终 ISO：`build/release/Aurora-OS-beta-20261221-vscode5.iso`，38,789,120 字节，sha256 `6fe99f069a6410d0fdcc993194e822bbe9a4c452aba76eb2daa84e5d67bcf5da`（卷标 `AuroraOS_BETA`）。
- QEMU KVM + OVMF 无盘 + QMP（`.scratch/qmp_vscode5_test.py`、`.scratch/qmp_vscode5b_test.py`）：
  - `v5-0-initial.png`：开机默认 2 会话仍是单窗全局标签条（会话1/会话2），**不分屏**；
  - `v5-1-ctx-menu.png`：右键会话1 tab 打开三项菜单（左右分屏/上下分屏置灰规则按容量判定，取消分屏置灰）；
  - `v5-2-split-right.png`：选“左右分屏”后，**只有选中的会话1** 切到右窗格，左窗格保留会话2（各自贴顶 tab 栏与 `× + ∨`）；
  - `v5b-6-right-ctx.png` / `v5b-7-nested.png`：先在设置页把会话上限 2→4 保存（串口 `设置: 草稿会话上限=4`、`设置: 关闭（保存=true）会话上限=4`），再对右窗格会话1 选“上下分屏”，新 shell 会话3 在下侧成窗，形成左侧全高会话2 + 右上会话1 + 右下会话3 的混合左右/上下布局；点击右下正文后光标切到右下会话3；
  - `v5b-10-cancelled.png`：右键选“取消分屏”后合并回单窗全局标签条（会话1/2/3）；
  - `v5b-11-vertical.png`：未分屏下右键会话1 选“上下分屏”，上窗格保留会话2/3 两个 tab，下窗格为会话1（默认不分屏仍可单独上下分屏）；
  - 串口日志 `.scratch/vscode5b-serial.txt`：`分屏: 会话 0 从窗格 0 切出到窗格 1（左右）`、`分屏: 窗格 1 单标签，请求新 shell 作下侧窗格`、`分屏: 新会话 2 在窗格 1 的下侧成窗`、`分屏: 取消分屏 ⇒ 合并为单窗`、`分屏: 会话 0 从窗格 0 切出到窗格 1（上下）`。
- VMware Workstation Pro：停机后将 VMX 光驱切到 `Aurora-OS-beta-20261221-vscode5.iso` 并启动，截图 `.scratch/vmware-vscode5.png` 为默认单窗全局标签条（会话1/会话2）。
- 尚未验证：VMware 内右键交互/嵌套分屏目视连拍（QMP 已测）；默认会话上限 2 时只能两窗，三/四窗混合嵌套需在设置页把上限调到 4（串口与存储语义未改）；4 会话每窗格逐一关闭/新建的连拍；全量 `aurora.py test` 矩阵、Miri、CI；AOCI 索引未更新（AOCI MCP 本会话不可用）。